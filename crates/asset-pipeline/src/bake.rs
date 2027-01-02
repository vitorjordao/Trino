//! Bake: manifest + masters → native binary blobs + `index.toml`.
//!
//! PC blob formats (little-endian):
//! - `<hash>.sprite`: magic `TSPR`, u32 width, u32 height, RGBA8 pixels.
//!   `TSPM` (or `TSPD`: `mip_alpha = "data"`) is the same layout for a
//!   sprite with `mipmaps = true`
//!   (Bongo-Kart #178): the PC's native profile and the Web make its
//!   mipmap chain from these pixels at upload (`trino_core::mip`).
//! - `<hash>.3ds.sprite`: the same, holding what the 3DS samples from the
//!   sprite's 3DS format (`crate::texture`), written when that format is not
//!   RGBA8. The PC's 3DS profile draws it instead (`preview_3ds` in the
//!   index).
//! - `<hash>.bc`: magic `TBCN`, u32 width, u32 height, u32 format
//!   (`BcFormat::code`: 1, 3, 7), the blocks — written when the sprite's PC
//!   format is BCn (`compressed` in the index). The PC's native profile
//!   uploads it where the GPU samples BC and decodes it where it doesn't;
//!   the `.sprite` master stays for the tools and the 3DS profile. A package
//!   has one of the two ([`Blocks`]): the blocks alone are a sprite's `file`
//!   (`crate::texture::bc::BLOCKS`). A mipmapped sprite's file holds every level, level after level (`trino_core::mip::levels`
//!   of them, the blocks of the chain the master makes).
//! - `<hash>.ktx2`: a KTX2 file of Basis Universal data (`crate::texture::ktx2`),
//!   written by a Web bake when the sprite's Web format is `KTX2-ETC1S` or
//!   `KTX2-UASTC` (`ktx2` in the index). The browser transcodes it to what
//!   its GPU samples, or to RGBA8. The pack and the bundles hold it in the
//!   master's place.
//! - `<hash>.sound`: a `TSN2` sound or track (`trino_core::SoundBlob`):
//!   codec (PCM16 or Ogg Vorbis, `crate::audio`), default bus, loop and
//!   stream flags, rate, frames, payload. (v1 `TSND` — f32 mono — still
//!   loads.)
//! - `<hash>.mixer`: the project's mix (`assets/audio.toml`) as `TMIX`
//!   (`trino_core::MixerConfig`), logical path `audio/mixer`.
//! - `<hash>.blob`, logical path `net/config` (PC and Web, issue #67):
//!   `trino.toml`'s `[players]` and `[net]` as `key = value` lines.
//! - `<hash>.blob`, logical path `package/left_out` (PC and Web, issue #201):
//!   in a package with a content profile, the groups it left out.
//! - `<hash>.blob`, logical path `quality/presets` (PC and Web): the
//!   project's quality presets (`crate::quality`), `key=value` text.
//!
//! Writes are skipped when the output bytes are unchanged, so watchers can
//! diff by "did the file change" and reload only what moved.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use trino_core::asset_id;
use trino_core::mip::MipAlpha;

use crate::manifest::{Manifest, Platform};
use crate::record::{BakeMode, Session, UnitBake, chain, grading_lut, model_inputs};
use crate::resolve::resolve_source;
use crate::texture::TexKind;
use crate::texture::bc::{BESIDE_MASTER, BlockSprite, Traits};

#[derive(Debug)]
pub struct BakeError(pub Vec<String>);

impl fmt::Display for BakeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "asset bake failed with {} error(s):", self.0.len())?;
        for e in &self.0 {
            writeln!(f, "  - {e}")?;
        }
        Ok(())
    }
}

impl std::error::Error for BakeError {}

/// One baked asset, as recorded in `index.toml`.
#[derive(Debug, Clone, PartialEq)]
pub struct BakedEntry {
    pub logical: String,
    pub id: u32,
    pub kind: &'static str, // "sprite" | "sound" | "music" | "model" | "font" | "blob" | "mixer"
    pub file: String,       // output file name
    pub format: String,
    /// A sprite's 3DS preview file (PC bakes only, when its 3DS format
    /// loses something: `crate::texture::N3dsFormat::preview`).
    pub preview_3ds: Option<String>,
    /// A sprite's N64 format (PC bakes only, `crate::texture::N64Format`
    /// name): what the PC's strict mode checks TMEM by on the N64 profile
    /// (GitHub #125).
    pub n64_format: Option<String>,
    /// A sprite's BCn blocks (PC bakes only, when its PC format is BCn).
    pub compressed: Option<String>,
    /// A sprite's KTX2 file (Web bakes only, when its Web format is
    /// `KTX2-ETC1S` or `KTX2-UASTC`).
    pub ktx2: Option<String>,
    /// A `bake_light` sprite's twin with the light of its maps painted in, as
    /// the N64 draws it (PC bakes only), or a model's console-graded twin (when it names a
    /// `grading` LUT): what the PC's console profiles draw (issue #64).
    pub graded: Option<String>,
    /// A model's twin for the PC's 3DS profile, where its relief strip
    /// (issue #368) is not the one the N64 profile draws.
    pub graded_3ds: Option<String>,
    /// True if this bake changed the output bytes on disk.
    pub changed: bool,
    /// The groups whose bundles hold it (issue #56); empty = `boot`.
    pub groups: Vec<String>,
    /// A scene product (issue #381): its groups, which no manifest entry
    /// says. `None`: the manifest's.
    pub follows: Option<Vec<String>>,
    /// The scene a product is of (`scenes/<name>`).
    pub of: Option<String>,
}

#[derive(Debug, Default)]
pub struct BakeReport {
    pub entries: Vec<BakedEntry>,
    /// A recorded bake ([`bake_recorded`]): the units that baked because
    /// something they depend on changed (`sprites/x`, `anim/x`,
    /// `groups/x`), sorted. The others were kept.
    pub rebaked: Vec<String>,
}

impl BakeReport {
    pub fn changed_ids(&self) -> Vec<u32> {
        self.entries
            .iter()
            .filter(|e| e.changed)
            .map(|e| e.id)
            .collect()
    }
}

/// The bake of a development run (the PC hosts, before the first frame):
/// what changed since the last one, or everything with `TRINO_BAKE=full`.
pub fn bake_for_run(
    assets_root: &Path,
    platform: Platform,
    out_dir: &Path,
) -> Result<BakeReport, BakeError> {
    let threads = crate::par::default_threads();
    bake_recorded(
        assets_root,
        platform,
        out_dir,
        threads,
        BakeMode::from_env(),
    )
}

/// Bake every asset in `<assets_root>/manifest.toml` for `platform` into
/// `out_dir`. Collects **all** errors instead of stopping at the first.
pub fn bake_all(
    assets_root: &Path,
    platform: Platform,
    out_dir: &Path,
) -> Result<BakeReport, BakeError> {
    bake_all_with(
        assets_root,
        platform,
        out_dir,
        crate::par::default_threads(),
    )
}

/// Extra outputs of a PC bake besides the platform's own assets (issue #283).
///
/// Development bakes (`bake_all`, `bake_for_run`, the editor) turn every
/// preview on so console simulation profiles and strict mode work from the
/// same baked folder. Packaging ([`BakeOptions::for_pc_package`]) turns on
/// only what the packaged profile actually reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BakeOptions {
    pub threads: u32,
    /// Write `<id>.3ds.sprite` previews (and pack `SpritePreview3ds` in
    /// bundles) for the PC's 3DS simulation profile.
    pub preview_3ds: bool,
    /// Write `<id>.graded.model` console-graded twins (and pack
    /// `ModelGraded` in bundles) for the PC's N64/3DS simulation profiles.
    pub console_grading: bool,
    /// Record each sprite's `n64_format` in `index.toml` (reading N64
    /// sprite overrides) for strict-mode TMEM checks on the N64 profile.
    pub n64_format: bool,
    /// Remove loose copies of non-boot assets after packing them into
    /// `groups/<name>.tbnd`: a packaged PC host reads boot from loose
    /// files and non-boot groups only from their bundles.
    pub only_boot_loose: bool,
    /// What a sprite whose PC format is BCn is baked to (issue #309).
    pub blocks: Blocks,
}

/// The files of a sprite whose PC format is BCn. The 3DS profile draws the
/// master (or the 3DS preview), every other one the blocks
/// (`trino_runner_pc::upload_sprite`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocks {
    /// The blocks beside the RGBA8 master: development, where one folder
    /// serves every profile and tool.
    Beside,
    /// The blocks, no master.
    Alone,
    /// The master, no blocks.
    Out,
}

impl BakeOptions {
    /// Development bake: every console preview kept for local simulation.
    pub fn dev(threads: u32) -> BakeOptions {
        BakeOptions {
            threads,
            preview_3ds: true,
            console_grading: true,
            n64_format: true,
            only_boot_loose: false,
            blocks: Blocks::Beside,
        }
    }

    /// Packaged PC bake for `[pc] profile` (`"native"` by default): only the
    /// files that profile reads at runtime.
    pub fn for_pc_package(profile: &str, threads: u32) -> BakeOptions {
        let sim = profile.trim();
        let is_3ds = sim.eq_ignore_ascii_case("3ds") || sim.eq_ignore_ascii_case("n3ds");
        let is_n64 = sim.eq_ignore_ascii_case("n64");
        BakeOptions {
            threads,
            preview_3ds: is_3ds,
            console_grading: is_3ds || is_n64,
            n64_format: is_n64,
            only_boot_loose: true,
            blocks: if is_3ds { Blocks::Out } else { Blocks::Alone },
        }
    }
}

/// [`bake_all`] on `threads` workers (issue #101): sprites, sounds and
/// models bake in parallel; the files, the report and the errors are the
/// same, in the same order, for any count.
pub fn bake_all_with(
    assets_root: &Path,
    platform: Platform,
    out_dir: &Path,
    threads: u32,
) -> Result<BakeReport, BakeError> {
    bake_with_options(assets_root, platform, out_dir, BakeOptions::dev(threads))
}

/// [`bake_all_with`] with explicit [`BakeOptions`] (used by `package pc` to
/// omit console-only previews and duplicate loose copies of grouped assets).
pub fn bake_with_options(
    assets_root: &Path,
    platform: Platform,
    out_dir: &Path,
    opts: BakeOptions,
) -> Result<BakeReport, BakeError> {
    let session = Session::off(assets_root, platform, out_dir);
    bake_in(&session, assets_root, platform, out_dir, opts)
}

/// [`bake_all_with`] over the bake record (issue #224, [`crate::record`]):
/// with [`BakeMode::Changed`] only the assets something changed for bake,
/// and the folder ends byte for byte what a clean bake writes;
/// [`BakeMode::Full`] bakes them all. Both leave the record of it.
pub fn bake_recorded(
    assets_root: &Path,
    platform: Platform,
    out_dir: &Path,
    threads: u32,
    mode: BakeMode,
) -> Result<BakeReport, BakeError> {
    bake_recorded_until(assets_root, platform, out_dir, threads, mode, None)
}

/// [`bake_recorded`] that ends with an error before its next unit once `stop`
/// is raised. What it baked by then is recorded, so the next bake goes on
/// from there.
pub(crate) fn bake_recorded_until(
    assets_root: &Path,
    platform: Platform,
    out_dir: &Path,
    threads: u32,
    mode: BakeMode,
    stop: Option<&std::sync::atomic::AtomicBool>,
) -> Result<BakeReport, BakeError> {
    let _turn = crate::record::turn(out_dir);
    let session = Session::open(assets_root, platform, out_dir, mode).until(stop);
    let result = bake_in(
        &session,
        assets_root,
        platform,
        out_dir,
        BakeOptions::dev(threads),
    );
    if result.is_ok() {
        session.sweep();
    }
    session.finish(result.is_ok());
    result
}

fn bake_in(
    session: &Session,
    assets_root: &Path,
    platform: Platform,
    out_dir: &Path,
    opts: BakeOptions,
) -> Result<BakeReport, BakeError> {
    let threads = opts.threads;
    let manifest =
        Manifest::load(&assets_root.join("manifest.toml")).map_err(|e| BakeError(vec![e]))?;

    let mut errors = Vec::new();
    let mut by_id: BTreeMap<u32, String> = BTreeMap::new();
    let mut report = BakeReport::default();

    if let Err(e) = std::fs::create_dir_all(out_dir) {
        return Err(BakeError(vec![format!(
            "cannot create {}: {e}",
            out_dir.display()
        )]));
    }

    // Handles are checked in manifest order first (serial), then the
    // assets bake on the workers.
    let mut sprites = Vec::new();
    for (name, decl) in &manifest.sprites {
        let logical = format!("sprites/{name}");
        let id = asset_id(&logical);
        if let Some(other) = by_id.insert(id, logical.clone()) {
            errors.push(format!("hash collision between `{other}` and `{logical}`"));
            continue;
        }
        // A data map shades a surface, which no console does.
        if decl.bakes_on(platform) {
            sprites.push((logical, id, decl));
        }
    }
    let baked = crate::par::map_ordered(threads, &sprites, |(logical, id, decl)| {
        let (logical, id) = (logical.clone(), *id);
        let inputs = || {
            let mut files = chain(assets_root, platform, &decl.file)?;
            // The PC's bake decides the N64's format from the N64's master.
            if platform == Platform::Pc && opts.n64_format {
                files.extend(chain(assets_root, Platform::N64, &decl.file)?);
            }
            // The light the consoles' color carries comes from other maps.
            for map in manifest.light_maps(decl) {
                files.extend(chain(assets_root, Platform::Pc, &map.file)?);
            }
            Some(files)
        };
        let settings = (decl, manifest.light_maps(decl).collect::<Vec<_>>());
        one_entry(session, &logical.clone(), &settings, inputs, || {
            let source = resolve_source(assets_root, platform, &decl.file)?;
            let (w, h, mut rgba) = decl.decode(&source)?;
            // (What a shot of a console's look draws: `xtask scene shot`.)
            if matches!(platform, Platform::N64 | Platform::N3ds) {
                manifest.paint_light(assets_root, decl, w, h, &mut rgba)?;
            }
            if decl.chain().is_some() && !trino_core::mip::chainable(w, h) {
                return Err(format!(
                    "sprite `{logical}`: {} needs power-of-two sides of at least {} texels \
                     ({w}x{h})",
                    match decl.tex_kind() {
                        TexKind::Color => "mipmaps = true".to_string(),
                        kind => format!("`kind = \"{}\"` has mipmaps, which", kind.name()),
                    },
                    trino_core::mip::MIN_SIDE
                ));
            }
            // The PC keeps the master plus its own BCn and, when requested,
            // the 3DS preview; a package leaves out what its profile never
            // draws ([`Blocks`]).
            // A console bake here only decides the format (their bakers
            // convert: `xtask/src/{n64,n3ds}.rs`).
            // The N64's own master when it overrides this one (its format is
            // chosen from what the N64 build stages).
            // (A data map has no format on a console, and no preview.)
            let data = decl.tex_kind().is_data();
            let opts = BakeOptions {
                n64_format: opts.n64_format && !data,
                preview_3ds: opts.preview_3ds && !data,
                ..opts
            };
            let n64 = match (platform, opts.n64_format) {
                (Platform::Pc, true) => {
                    let n64 = resolve_source(assets_root, Platform::N64, &decl.file)?;
                    if n64 == source && decl.bake_light.is_none() {
                        None
                    } else {
                        let (w, h, mut px) = decl.decode(&n64)?;
                        manifest.paint_light(assets_root, decl, w, h, &mut px)?;
                        Some((w, h, px))
                    }
                }
                _ => None,
            };
            // The 3DS's color, when the light of its maps is painted in.
            let mut lit = None;
            if platform == Platform::Pc && opts.preview_3ds && decl.bake_light.is_some() {
                let mut px = rgba.clone();
                manifest.paint_light(assets_root, decl, w, h, &mut px)?;
                lit = Some(px);
            }
            // What the N64 draws, for the PC's N64 profile. (An N64 master of
            // another size has no place in this one's.)
            let painted = n64.as_ref().filter(|(nw, nh, _)| {
                decl.bake_light.is_some() && opts.console_grading && (*nw, *nh) == (w, h)
            });
            let (graded, lit_changed) = match painted {
                Some((w, h, px)) => {
                    let file = format!("{id:08x}.graded.sprite");
                    let changed = session.write(&file, &tspr_chain(*w, *h, px, None))?;
                    (Some(file), changed)
                }
                None => (None, false),
            };
            let t = bake_texture(
                session,
                id,
                &logical,
                (platform, opts),
                (crate::texture::Source::Sprite, decl.chain()),
                &|p| decl.settings(p),
                Masters {
                    main: (w, h, &rgba),
                    n64: n64.as_ref().map(|(w, h, px)| (*w, *h, &px[..])),
                    n3ds: lit.as_deref(),
                },
            )?;
            let (file, changed) = match t.blocks {
                Some(blocks) => (blocks, false),
                None => {
                    let file = format!("{id:08x}.sprite");
                    let master = tspr_chain(w, h, &rgba, decl.chain());
                    let changed = session.write(&file, &master)?;
                    (file, changed)
                }
            };
            Ok(BakedEntry {
                logical: logical.clone(),
                id,
                kind: "sprite",
                file,
                format: t.format,
                preview_3ds: t.preview_3ds,
                n64_format: t.n64_format,
                compressed: t.compressed,
                ktx2: t.ktx2,
                graded,
                graded_3ds: None,
                changed: changed || lit_changed || t.changed,
                groups: Vec::new(),
                follows: None,
                of: None,
            })
        })
    });
    for result in baked {
        match result {
            Ok(entry) => report.entries.push(entry),
            Err(e) => errors.push(e),
        }
    }

    // Sounds and music share the blob format (`TSN2`, `crate::audio`); the
    // kind drives which audio registry they land in at load time. The PC
    // and the Web get their codec; a console bake writes PCM16 of what the
    // console will play (its own bakers make the real files in xtask).
    let audio_sections = [
        ("sounds", "sound", false, &manifest.sounds),
        ("music", "music", true, &manifest.music),
    ];
    let mut sounds = Vec::new();
    for (prefix, kind, music, section) in audio_sections {
        for (name, decl) in section {
            let logical = format!("{prefix}/{name}");
            let id = asset_id(&logical);
            if let Some(other) = by_id.insert(id, logical.clone()) {
                errors.push(format!("hash collision between `{other}` and `{logical}`"));
                continue;
            }
            sounds.push((logical, id, kind, music, decl));
        }
    }
    let baked = crate::par::map_ordered(threads, &sounds, |(logical, id, kind, music, decl)| {
        let (logical, id, kind, music) = (logical.clone(), *id, *kind, *music);
        let inputs = || chain(assets_root, platform, &decl.file);
        one_entry(session, &logical.clone(), decl, inputs, || {
            let source = resolve_source(assets_root, platform, &decl.file)?;
            let settings = decl
                .audio_settings(music, platform)
                .map_err(|e| format!("`{logical}`: {e}"))?;
            let master = decode_master(&source)?;
            let enc = crate::audio::encode(platform, &settings, &master, id)
                .map_err(|e| format!("`{logical}`: {e}"))?;
            let (blob, format) = match enc.blob {
                Some(blob) if matches!(platform, Platform::Pc | Platform::Web) => {
                    (blob, settings.codec.label().to_uppercase())
                }
                _ => {
                    // N64 Opus has no host decode: the master at its rate.
                    let played = enc
                        .decoded
                        .clone()
                        .unwrap_or_else(|| enc.reference(&master));
                    let pcm: Vec<u8> = crate::audio::to_pcm16(&played)
                        .iter()
                        .flat_map(|s| s.to_le_bytes())
                        .collect();
                    let blob = crate::audio::sound_blob(
                        trino_core::SoundCodec::Pcm16,
                        &settings,
                        enc.rate,
                        1,
                        played.len(),
                        &pcm,
                    );
                    (blob, format!("PCM16 ({})", settings.codec.label()))
                }
            };
            let file = format!("{id:08x}.sound");
            let changed = session.write(&file, &blob)?;
            Ok(BakedEntry {
                logical: logical.clone(),
                id,
                kind,
                file,
                format,
                preview_3ds: None,
                n64_format: None,
                compressed: None,
                ktx2: None,
                graded: None,
                graded_3ds: None,
                changed,
                groups: Vec::new(),
                follows: None,
                of: None,
            })
        })
    });
    for result in baked {
        match result {
            Ok(entry) => report.entries.push(entry),
            Err(e) => errors.push(e),
        }
    }

    // The project's mix (`assets/audio.toml`) → the `audio/mixer` asset.
    let mix_path = assets_root.join(crate::audio::MixFile::FILE);
    if mix_path.exists() {
        let logical = trino_core::MixerConfig::LOGICAL.to_string();
        let id = asset_id(&logical);
        let result = (|| -> Result<BakedEntry, String> {
            if let Some(other) = by_id.insert(id, logical.clone()) {
                return Err(format!("hash collision between `{other}` and `{logical}`"));
            }
            let text = std::fs::read_to_string(&mix_path)
                .map_err(|e| format!("{}: {e}", mix_path.display()))?;
            let blob = crate::audio::MixFile::parse(&text)
                .and_then(|m| m.bake())
                .map_err(|e| format!("{}: {e}", mix_path.display()))?;
            let file = format!("{id:08x}.mixer");
            let changed = session.write(&file, &blob)?;
            Ok(BakedEntry {
                logical: logical.clone(),
                id,
                kind: "mixer",
                file,
                format: "TMIX".into(),
                preview_3ds: None,
                n64_format: None,
                compressed: None,
                ktx2: None,
                graded: None,
                graded_3ds: None,
                changed,
                groups: Vec::new(),
                follows: None,
                of: None,
            })
        })();
        match result {
            Ok(entry) => report.entries.push(entry),
            Err(e) => errors.push(e),
        }
    }

    // The project's quality presets (`[pc.quality]`, `assets/quality.ron`)
    // → the `quality/presets` blob, for the PC and the Web (the consoles'
    // presets are fixed). Nothing to carry when the project changes none.
    if matches!(platform, Platform::Pc | Platform::Web) {
        let root = assets_root.parent().unwrap_or(assets_root);
        let result = crate::quality::ProjectQuality::load(root).and_then(|q| {
            if !root.join(&q.presets).exists() && q.default == "auto" {
                return Ok(None);
            }
            let logical = crate::quality::LOGICAL.to_string();
            let id = asset_id(&logical);
            if let Some(other) = by_id.insert(id, logical.clone()) {
                return Err(format!("hash collision between `{other}` and `{logical}`"));
            }
            let blob = q.bake(root)?;
            let file = format!("{id:08x}.blob");
            let changed = session.write(&file, &blob)?;
            Ok(Some(BakedEntry {
                logical,
                id,
                kind: "blob",
                file,
                format: "TEXT".into(),
                preview_3ds: None,
                n64_format: None,
                compressed: None,
                ktx2: None,
                graded: None,
                graded_3ds: None,
                changed,
                groups: Vec::new(),
                follows: None,
                of: None,
            }))
        });
        match result {
            Ok(Some(entry)) => report.entries.push(entry),
            Ok(None) => {}
            Err(e) => errors.push(e),
        }
    }

    // A package's content profile (issue #201): what it left out, so a host
    // can name a group the game asks for in vain.
    if matches!(platform, Platform::Pc | Platform::Web)
        && let Some(profile) = crate::profile::selected()
        && !manifest.left_out.groups.is_empty()
    {
        let logical = trino_core::group::LEFT_OUT.to_string();
        let id = asset_id(&logical);
        let file = format!("{id:08x}.blob");
        match session.write(&file, &profile.blob(&manifest.left_out.groups)) {
            Ok(changed) => report.entries.push(BakedEntry {
                logical,
                id,
                kind: "blob",
                file,
                format: "TEXT".into(),
                preview_3ds: None,
                n64_format: None,
                compressed: None,
                ktx2: None,
                graded: None,
                graded_3ds: None,
                changed,
                groups: Vec::new(),
                follows: None,
                of: None,
            }),
            Err(e) => errors.push(e),
        }
    }

    // `trino.toml`'s `[players]` and `[net]` → the `net/config` blob, for
    // the PC and the Web (issue #67: the hosts that seat pads and run
    // network sessions). Nothing when the project declares neither.
    if matches!(platform, Platform::Pc | Platform::Web) {
        let root = assets_root.parent().unwrap_or(assets_root);
        let result = crate::net::ProjectNet::load(root).and_then(|n| {
            if !n.declared {
                return Ok(None);
            }
            let logical = crate::net::LOGICAL.to_string();
            let id = asset_id(&logical);
            if let Some(other) = by_id.insert(id, logical.clone()) {
                return Err(format!("hash collision between `{other}` and `{logical}`"));
            }
            let file = format!("{id:08x}.blob");
            let changed = session.write(&file, &n.bake())?;
            Ok(Some(BakedEntry {
                logical,
                id,
                kind: "blob",
                file,
                format: "TEXT".into(),
                preview_3ds: None,
                n64_format: None,
                compressed: None,
                ktx2: None,
                graded: None,
                graded_3ds: None,
                changed,
                groups: Vec::new(),
                follows: None,
                of: None,
            }))
        });
        match result {
            Ok(Some(entry)) => report.entries.push(entry),
            Ok(None) => {}
            Err(e) => errors.push(e),
        }
    }

    // The project's UI screens (`ui/*.ui.ron`) and string tables
    // (`assets/i18n/*.ron`) → `ui/<name>` and `i18n/<lang>` blobs, on every
    // target (issue #58).
    {
        let root = assets_root.parent().unwrap_or(assets_root);
        match crate::ui::bake_through(root, &manifest, platform, Some(session)) {
            Ok(blobs) => {
                for b in blobs {
                    let id = asset_id(&b.logical);
                    if let Some(other) = by_id.insert(id, b.logical.clone()) {
                        errors.push(format!(
                            "hash collision between `{other}` and `{}`",
                            b.logical
                        ));
                        continue;
                    }
                    let file = format!("{id:08x}.blob");
                    let format = String::from_utf8_lossy(&b.bytes[..4]).into_owned();
                    match session.write(&file, &b.bytes) {
                        Ok(changed) => report.entries.push(BakedEntry {
                            logical: b.logical,
                            id,
                            kind: "blob",
                            file,
                            format,
                            preview_3ds: None,
                            n64_format: None,
                            compressed: None,
                            ktx2: None,
                            graded: None,
                            graded_3ds: None,
                            changed,
                            groups: Vec::new(),
                            follows: None,
                            of: None,
                        }),
                        Err(e) => errors.push(e),
                    }
                }
            }
            Err(e) => errors.push(e),
        }
    }

    // What baked scenes ask of the models (`Auto` colliders, levels of
    // detail), collected as they bake (no second bake per scene).
    let mut facts = crate::model::ModelFacts::default();
    let mut models = Vec::new();
    for (name, decl) in &manifest.models {
        let logical = format!("models/{name}");
        let id = asset_id(&logical);
        if let Some(other) = by_id.insert(id, logical.clone()) {
            errors.push(format!("hash collision between `{other}` and `{logical}`"));
            continue;
        }
        if !decl.bakes_for(platform) {
            continue;
        }
        models.push((logical, id, decl));
    }
    // One read of each surface palette, however many models name it.
    let palettes = crate::palette::PaletteMemo::default();
    let names = models.iter().filter_map(|m| m.0.strip_prefix("models/"));
    let sources = crate::model::ModelSources::new(&manifest, names);
    let baked = crate::par::map_ordered(threads, &models, |(logical, id, decl)| {
        let (logical, id) = (logical.clone(), *id);
        let name = logical.strip_prefix("models/").unwrap_or(&logical);
        let lut = grading_lut(&manifest, platform, decl.grading.as_deref());
        // The palette's textures: a console's colors are their means, and
        // so are the PC's console twin's (issue #367).
        let palette = decl.palette.as_deref();
        let twin = platform == Platform::Pc && opts.console_grading;
        let sprites = palette
            .map(|p| crate::palette::sprite_files(assets_root, &manifest, p))
            .unwrap_or_default();
        let inputs = || {
            let mut files = model_inputs(assets_root, platform, &decl.file)?;
            if let (Some(edges), Some(source)) = (&decl.relief_edges, &decl.relief_source) {
                files.extend(source.inputs(platform, &edges.material)?);
                // The consoles' twins read the height as theirs.
                if twin {
                    for p in [Platform::N64, Platform::N3ds] {
                        files.extend(source.inputs(p, &edges.material)?);
                    }
                }
            }
            if let Some((by, file)) = lut {
                files.extend(chain(assets_root, by, file)?);
            }
            if let Some(p) = palette {
                files.extend(crate::palette::inputs(assets_root, &manifest, platform, p)?);
                if twin {
                    let n64 = Platform::N64;
                    files.extend(crate::palette::inputs(assets_root, &manifest, n64, p)?);
                }
            }
            Some(files)
        };
        let key = logical.clone();
        // (Other levels of it are not another mesh: each has its own entry.)
        let settings = crate::manifest::ModelDecl {
            lods: None,
            ..(*decl).clone()
        };
        let made = session.unit(&key, &(settings, lut, sprites), inputs, || {
            let source = resolve_source(assets_root, platform, &decl.file)?;
            // A console's bake here (tools) grades like the console's own,
            // and holds the console's skeleton budget (issue #178).
            let mut model_opts =
                manifest.model_options(assets_root, platform, name, decl, &palettes)?;
            model_opts.grading =
                manifest.console_grading(assets_root, platform, decl.grading.as_deref())?;
            let (blob, lod_error) = sources.bake(&manifest, name, &source, &model_opts)?;
            let file = format!("{id:08x}.model");
            let mut changed = session.write(&file, &blob)?;
            // What the PC's console profiles draw instead: the consoles'
            // graded colors (issue #64) and a palette's mean colors (issue
            // #367), both of which the PC itself does when it draws, and
            // their relief strip (issue #368), each console's where they
            // differ.
            let (mut graded, mut graded_3ds) = (None, None);
            if twin {
                let lut = match &decl.grading {
                    Some(g) => Some(manifest.lut_blob(assets_root, Platform::N64, g)?),
                    None => None,
                };
                let [n64, n3ds] = [Platform::N64, Platform::N3ds].map(|p| decl.relief_on(p));
                // (A level is cut without the strip, whatever the console.)
                let level = decl.generated.is_some();
                let own_3ds = !level && n3ds != n64;
                let mut cut = |strip, suffix: &str| -> Result<String, String> {
                    let mut twin_opts = decl.options_for(platform, name);
                    twin_opts.grading = lut.clone();
                    twin_opts.relief = strip;
                    twin_opts.palette = manifest
                        .palette_bake(assets_root, Platform::N64, decl, &palettes)
                        .map_err(|e| format!("`{logical}`: {e}"))?;
                    let (mesh, _) = sources.bake(&manifest, name, &source, &twin_opts)?;
                    let file = format!("{id:08x}.{suffix}.model");
                    changed |= session.write(&file, &mesh)?;
                    Ok(file)
                };
                let colored = lut.is_some() || decl.palette.is_some();
                if colored || own_3ds || (!level && n64 != model_opts.relief) {
                    graded = Some(cut(n64, "graded")?);
                }
                // (Never alone: a bundle tells the two apart by their order.)
                if own_3ds {
                    graded_3ds = Some(cut(n3ds, "3ds")?);
                }
            }
            let entry = BakedEntry {
                logical: logical.clone(),
                id,
                kind: "model",
                file,
                format: "TMDL".into(),
                preview_3ds: None,
                n64_format: None,
                compressed: None,
                ktx2: None,
                graded,
                graded_3ds,
                changed,
                groups: Vec::new(),
                follows: None,
                of: None,
            };
            Ok(UnitBake {
                entries: vec![entry],
                ..UnitBake::of_model(&blob, lod_error)
            })
        });
        sources.done(&manifest, name);
        made
    });
    for ((logical, _, decl), result) in models.iter().zip(baked) {
        match result {
            Ok(made) => {
                facts.add(logical, decl, &made);
                report.entries.extend(made.entries);
            }
            Err(e) => errors.push(e),
        }
    }

    // A collider keeps its model's bounds where the platform does not draw it,
    // nor bake it (issue #381).
    if !manifest.scenes.is_empty() {
        for (name, decl) in &manifest.models {
            if !decl.bakes_for(platform)
                && let Some(b) = crate::model::pc_bounds(assets_root, decl)
            {
                facts.bounds.insert(format!("models/{name}"), b);
            }
        }
    }

    // Fonts bake on the workers too: choosing an atlas's format measures
    // every candidate (ETC1 among them), and a project with thirty sizes
    // of a font spent most of its bake here, one atlas at a time.
    let mut fonts = Vec::new();
    for (name, decl) in &manifest.fonts {
        let logical = format!("fonts/{name}");
        let id = asset_id(&logical);
        if let Some(other) = by_id.insert(id, logical.clone()) {
            errors.push(format!("hash collision between `{other}` and `{logical}`"));
            continue;
        }
        fonts.push((logical, id, decl));
    }
    let baked = crate::par::map_ordered(threads, &fonts, |(logical, id, decl)| {
        let (logical, id) = (logical.clone(), *id);
        let inputs = || chain(assets_root, platform, &decl.file);
        session.unit(&logical.clone(), decl, inputs, || {
            let source = resolve_source(assets_root, platform, &decl.file)?;
            let font = crate::font::bake_font(&source, decl)
                .map_err(|e| format!("font `{logical}`: {e}"))?;
            // The atlas is a sprite under the font's own handle
            // (`text::atlas_of`); the table is the `font` entry.
            let table_file = format!("{id:08x}.font");
            let table_changed = session.write(&table_file, &font.table)?;
            let t = bake_texture(
                session,
                id,
                &logical,
                (platform, opts),
                (crate::texture::Source::FontAtlas, None),
                &|p| decl.settings(p),
                Masters {
                    main: (font.width, font.height, &font.rgba),
                    n64: None,
                    n3ds: None,
                },
            )?;
            let (sprite_file, sprite_changed) = match t.blocks {
                Some(blocks) => (blocks, false),
                None => {
                    let file = format!("{id:08x}.sprite");
                    let atlas = tspr(font.width, font.height, &font.rgba);
                    let changed = session.write(&file, &atlas)?;
                    (file, changed)
                }
            };
            let entries = vec![
                BakedEntry {
                    logical: logical.clone(),
                    id,
                    kind: "sprite",
                    file: sprite_file,
                    format: t.format,
                    preview_3ds: t.preview_3ds,
                    n64_format: t.n64_format,
                    compressed: t.compressed,
                    ktx2: t.ktx2,
                    graded: None,
                    graded_3ds: None,
                    changed: sprite_changed || t.changed,
                    groups: Vec::new(),
                    follows: None,
                    of: None,
                },
                BakedEntry {
                    logical: logical.clone(),
                    id,
                    kind: "font",
                    file: table_file,
                    format: "TFNT".into(),
                    preview_3ds: None,
                    n64_format: None,
                    compressed: None,
                    ktx2: None,
                    graded: None,
                    graded_3ds: None,
                    changed: table_changed,
                    groups: Vec::new(),
                    follows: None,
                    of: None,
                },
            ];
            Ok(UnitBake {
                entries,
                ..UnitBake::default()
            })
        })
    });
    for result in baked {
        match result {
            Ok(made) => report.entries.extend(made.entries),
            Err(e) => errors.push(e),
        }
    }

    for (name, decl) in &manifest.blobs {
        let logical = format!("blobs/{name}");
        let id = asset_id(&logical);
        if let Some(other) = by_id.insert(id, logical.clone()) {
            errors.push(format!("hash collision between `{other}` and `{logical}`"));
            continue;
        }
        let inputs = || chain(assets_root, platform, &decl.file);
        let result = one_entry(session, &logical, decl, inputs, || {
            let source = resolve_source(assets_root, platform, &decl.file)?;
            let bytes = std::fs::read(&source).map_err(|e| format!("{}: {e}", source.display()))?;
            let file = format!("{id:08x}.blob");
            let changed = session.write(&file, &bytes)?;
            Ok(BakedEntry {
                logical: logical.clone(),
                id,
                kind: "blob",
                file,
                format: "RAW".into(),
                preview_3ds: None,
                n64_format: None,
                compressed: None,
                ktx2: None,
                graded: None,
                graded_3ds: None,
                changed,
                groups: Vec::new(),
                follows: None,
                of: None,
            })
        });
        match result {
            Ok(entry) => report.entries.push(entry),
            Err(e) => errors.push(e),
        }
    }

    // Tuning tables (issue #184): the PC alone follows a blob; everything
    // else runs on the constants in the game's code.
    if platform == Platform::Pc {
        for (name, decl) in manifest.tuning.iter().filter(|(_, d)| d.live) {
            let logical = format!("tuning/{name}");
            let id = asset_id(&logical);
            if let Some(other) = by_id.insert(id, logical.clone()) {
                errors.push(format!("hash collision between `{other}` and `{logical}`"));
                continue;
            }
            let inputs = || Some(decl.inputs());
            let result = one_entry(session, &logical, decl, inputs, || {
                let blob = decl.load(assets_root)?.def.to_blob();
                let file = format!("{id:08x}.blob");
                let changed = session.write(&file, &blob)?;
                Ok(BakedEntry {
                    logical: logical.clone(),
                    id,
                    kind: "blob",
                    file,
                    format: "TTUN".into(),
                    preview_3ds: None,
                    n64_format: None,
                    compressed: None,
                    ktx2: None,
                    graded: None,
                    graded_3ds: None,
                    changed,
                    groups: Vec::new(),
                    follows: None,
                    of: None,
                })
            });
            match result {
                Ok(entry) => report.entries.push(entry),
                Err(e) => errors.push(e),
            }
        }
    }

    for (name, decl) in &manifest.particles {
        let logical = format!("particles/{name}");
        let id = asset_id(&logical);
        if let Some(other) = by_id.insert(id, logical.clone()) {
            errors.push(format!("hash collision between `{other}` and `{logical}`"));
            continue;
        }
        let result = (|| -> Result<BakedEntry, String> {
            let source = resolve_source(assets_root, platform, &decl.file)?;
            let blob = crate::particles::bake(&source, platform)?;
            let file = format!("{id:08x}.blob");
            let changed = session.write(&file, &blob)?;
            // An effect is a blob to every loader (`Platform::blob`).
            Ok(BakedEntry {
                logical: logical.clone(),
                id,
                kind: "blob",
                file,
                format: "TPFX".into(),
                preview_3ds: None,
                n64_format: None,
                compressed: None,
                ktx2: None,
                graded: None,
                graded_3ds: None,
                changed,
                groups: Vec::new(),
                follows: None,
                of: None,
            })
        })();
        match result {
            Ok(entry) => report.entries.push(entry),
            Err(e) => errors.push(e),
        }
    }

    // Grading LUTs (issue #64): `TLUT` blobs for the PC and the Web, which
    // grade at run time; the consoles' assets are graded by their bake.
    if matches!(platform, Platform::Pc | Platform::Web) {
        for name in manifest.luts.keys() {
            let logical = format!("luts/{name}");
            let id = asset_id(&logical);
            if let Some(other) = by_id.insert(id, logical.clone()) {
                errors.push(format!("hash collision between `{other}` and `{logical}`"));
                continue;
            }
            let result = (|| -> Result<BakedEntry, String> {
                let blob = manifest.lut_blob(assets_root, platform, &logical)?;
                let file = format!("{id:08x}.blob");
                let changed = session.write(&file, &blob)?;
                // A LUT is a blob to every loader; hosts upload it to the
                // renderer by its magic (`PcRenderer::take_lut_blob`).
                Ok(BakedEntry {
                    logical: logical.clone(),
                    id,
                    kind: "blob",
                    file,
                    format: "TLUT".into(),
                    preview_3ds: None,
                    n64_format: None,
                    compressed: None,
                    ktx2: None,
                    graded: None,
                    graded_3ds: None,
                    changed,
                    groups: Vec::new(),
                    follows: None,
                    of: None,
                })
            })();
            match result {
                Ok(entry) => report.entries.push(entry),
                Err(e) => errors.push(e),
            }
        }
    }

    // Surface palettes (issue #367): the `TPAL` table and the layers of its
    // two texture arrays, for the PC and the Web. A console's models hold
    // the colors.
    if matches!(platform, Platform::Pc | Platform::Web) {
        for (name, decl) in &manifest.palettes {
            let logical = format!("surfaces/{name}");
            if !manifest.palette_bakes_for(&logical, platform) {
                continue;
            }
            match bake_palette(
                session,
                (assets_root, platform, threads),
                &manifest,
                (&logical, decl),
                &mut by_id,
            ) {
                Ok(entries) => report.entries.extend(entries),
                Err(e) => errors.push(e),
            }
        }
    }

    // Scenes on the workers: each reads the project's whole library.
    let mut scenes = Vec::new();
    for (name, decl) in &manifest.scenes {
        let logical = format!("scenes/{name}");
        let id = asset_id(&logical);
        if let Some(other) = by_id.insert(id, logical.clone()) {
            errors.push(format!("hash collision between `{other}` and `{logical}`"));
            continue;
        }
        scenes.push((logical, id, decl));
    }
    facts.settle();
    // The models above, which the scenes' products are made from (#381).
    let model_files: Vec<(String, String)> = report
        .entries
        .iter()
        .filter(|e| e.kind == "model")
        .map(|e| (e.logical.clone(), e.file.clone()))
        .collect();
    facts.maps = match scenes.is_empty() {
        true => Default::default(),
        false => crate::model::model_maps(assets_root, platform, &manifest, &|name, _| {
            let logical = format!("models/{name}");
            let (_, file) = model_files.iter().find(|(l, _)| *l == logical)?;
            std::fs::read(out_dir.join(file)).ok()
        }),
    };
    // Built once, for the runs of every scene.
    if !scenes.is_empty() {
        facts.collision = crate::collision::ground_meshes(assets_root);
    }
    let scene_bake = crate::products::bake::SceneBake {
        assets_root,
        out_dir,
        manifest: &manifest,
        platform,
        session,
        facts: &facts,
        models: &model_files,
    };
    let baked = crate::par::map_ordered(threads, &scenes, |(logical, id, decl)| {
        scene_bake.bake(logical, *id, decl)
    });
    for result in baked {
        match result {
            Ok(entries) => {
                // (A product's id is its name's, which no asset asked for.)
                for e in entries.iter().filter(|e| e.of.is_some()) {
                    if let Some(other) = by_id.insert(e.id, e.logical.clone()) {
                        errors.push(format!(
                            "hash collision between `{other}` and `{}`",
                            e.logical
                        ));
                    }
                }
                report.entries.extend(entries);
            }
            Err(e) => errors.push(e),
        }
    }

    if !errors.is_empty() {
        return Err(BakeError(errors));
    }

    for e in &mut report.entries {
        e.groups = match &e.follows {
            Some(groups) => groups.clone(),
            None => manifest.bundles_of(&e.logical),
        };
    }
    write_bundles(&manifest, platform, out_dir, &report, session)
        .map_err(|e| BakeError(vec![e]))?;

    if opts.only_boot_loose {
        // Non-boot assets are loaded exclusively from `groups/<name>.tbnd`;
        // drop the loose copies this bake wrote so the package does not ship
        // every grouped asset twice.
        for e in report.entries.iter().filter(|e| !e.groups.is_empty()) {
            for f in [
                Some(&e.file),
                e.preview_3ds.as_ref(),
                e.compressed.as_ref(),
                e.ktx2.as_ref(),
                e.graded.as_ref(),
                e.graded_3ds.as_ref(),
            ]
            .into_iter()
            .flatten()
            {
                let p = out_dir.join(f);
                if let Err(err) = std::fs::remove_file(&p)
                    && err.kind() != std::io::ErrorKind::NotFound
                {
                    return Err(BakeError(vec![format!(
                        "cannot remove duplicate loose copy {}: {err}",
                        p.display()
                    )]));
                }
            }
        }
    }

    // A sprite whose N64 format changed with no new byte (a manifest edit)
    // still counts as changed: a running PC host re-uploads it and learns
    // the format its strict mode checks (GitHub #125).
    let before = std::fs::read_to_string(out_dir.join("index.toml")).unwrap_or_default();
    for e in report.entries.iter_mut().filter(|e| e.kind == "sprite") {
        if !e.changed && n64_format_in(&before, &e.logical) != e.n64_format.as_deref() {
            e.changed = true;
        }
    }

    // index.toml: deterministic (BTreeMap iteration order), snapshot-testable.
    let mut index = String::from("version = 1\n");
    for e in &report.entries {
        index.push_str(&format!(
            "\n[[asset]]\nlogical = \"{}\"\nid = {}\nkind = \"{}\"\nfile = \"{}\"\nformat = \"{}\"\n",
            e.logical, e.id, e.kind, e.file, e.format
        ));
        if let Some(of) = &e.of {
            index.push_str(&format!("of = \"{of}\"\n"));
        }
        if let Some(p) = &e.preview_3ds {
            index.push_str(&format!("preview_3ds = \"{p}\"\n"));
        }
        if let Some(c) = &e.compressed {
            index.push_str(&format!("compressed = \"{c}\"\n"));
        }
        if let Some(k) = &e.ktx2 {
            index.push_str(&format!("ktx2 = \"{k}\"\n"));
        }
        if let Some(g) = &e.graded {
            index.push_str(&format!("graded = \"{g}\"\n"));
        }
        if let Some(g) = &e.graded_3ds {
            index.push_str(&format!("graded_3ds = \"{g}\"\n"));
        }
        if !e.groups.is_empty() {
            let names: Vec<String> = e.groups.iter().map(|g| format!("\"{g}\"")).collect();
            index.push_str(&format!("groups = [{}]\n", names.join(", ")));
        }
        if let Some(f) = &e.n64_format {
            index.push_str(&format!("n64_format = \"{f}\"\n"));
        }
        if let Some((of, error)) = facts.level(&e.logical) {
            index.push_str(&format!("lod_of = \"{of}\"\nlod_error = {error:?}\n"));
        }
    }
    session
        .write("index.toml", index.as_bytes())
        .map_err(|e| BakeError(vec![e]))?;

    report.rebaked = session.ran();
    Ok(report)
}

/// [`Session::unit`] for an asset with one entry.
fn one_entry(
    session: &Session,
    logical: &str,
    settings: &dyn std::fmt::Debug,
    inputs: impl Fn() -> Option<Vec<String>>,
    bake: impl FnOnce() -> Result<BakedEntry, String>,
) -> Result<BakedEntry, String> {
    let made = session.unit(logical, settings, inputs, || {
        Ok(UnitBake {
            entries: vec![bake()?],
            ..UnitBake::default()
        })
    })?;
    made.entries
        .into_iter()
        .next()
        .ok_or_else(|| format!("`{logical}`: the bake record has no entry for it"))
}

/// The `n64_format` an earlier `index.toml` gave the sprite `logical`.
fn n64_format_in<'a>(index: &'a str, logical: &str) -> Option<&'a str> {
    let key = format!("logical = \"{logical}\"\n");
    index
        .split("[[asset]]")
        .filter(|a| a.contains(&key) && a.contains("kind = \"sprite\""))
        .find_map(|a| {
            a.lines()
                .find_map(|l| l.strip_prefix("n64_format = \""))
                .and_then(|v| v.strip_suffix('"'))
        })
}

/// `groups/<name>.tbnd` for every group but boot (issue #56): each entry's
/// baked files, compressed as the group says. Bundles of groups that no
/// longer exist are removed.
fn write_bundles(
    manifest: &Manifest,
    platform: Platform,
    out_dir: &Path,
    report: &BakeReport,
    session: &Session,
) -> Result<(), String> {
    use trino_core::bundle::EntryKind as K;
    let dir = out_dir.join("groups");
    let mut keep = Vec::new();
    for group in manifest.group_names().into_iter().skip(1) {
        let compression = manifest.compression(&group, platform)?;
        let mut parts = Vec::new();
        for e in report.entries.iter().filter(|e| e.groups.contains(&group)) {
            let kind =
                K::parse(e.kind).ok_or_else(|| format!("`{}`: kind {}", e.logical, e.kind))?;
            // A browser reads a texture's KTX2 file and nothing else of it
            // (issue #309): the master stays out.
            let alone = platform == Platform::Web && e.ktx2.is_some();
            let variants = [
                (kind, (!alone).then_some(&e.file)),
                (K::SpritePreview3ds, e.preview_3ds.as_ref()),
                (K::SpriteBc, e.compressed.as_ref()),
                (K::SpriteKtx2, e.ktx2.as_ref()),
                (K::ModelGraded, e.graded.as_ref()),
                // The 3DS profile's: the second of the kind.
                (K::ModelGraded, e.graded_3ds.as_ref()),
            ];
            for (kind, file) in variants {
                if let Some(f) = file {
                    parts.push((kind, e.id, f, session.output_hash(f)));
                }
            }
        }
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let file = format!("{group}.tbnd");
        let rel = format!("groups/{file}");
        let settings = (&group, &compression, &parts);
        let bytes = session.file_unit(
            &format!("groups/{group}"),
            &rel,
            &settings,
            || Some(Vec::new()),
            || {
                let mut b = crate::groups::BundleBuilder::new(&group, compression);
                for (kind, id, file, _) in &parts {
                    let p = out_dir.join(file);
                    let bytes = std::fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                    b.add_inline(*kind, *id, None, &bytes);
                }
                Ok(Some(b.finish()))
            },
        )?;
        if let Some(bytes) = bytes {
            session.write(&rel, &bytes)?;
        }
        keep.push(file);
    }
    if let Ok(read) = std::fs::read_dir(&dir) {
        for f in read.flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            if name.ends_with(".tbnd") && !keep.contains(&name) {
                let _ = std::fs::remove_file(f.path());
            }
        }
    }
    Ok(())
}

/// A `TSPR` blob: magic, u32 width, u32 height, RGBA8.
fn tspr(w: u32, h: u32, rgba: &[u8]) -> Vec<u8> {
    tspr_chain(w, h, rgba, None)
}

/// [`tspr`], or the same layout asking the PC and the Web for a mipmap
/// chain (Bongo-Kart #178) by its first four bytes
/// ([`trino_core::mip::sprite_tag`]).
fn tspr_chain(w: u32, h: u32, rgba: &[u8], chain: Option<MipAlpha>) -> Vec<u8> {
    let mut blob = Vec::with_capacity(12 + rgba.len());
    blob.extend_from_slice(trino_core::mip::sprite_tag(chain));
    blob.extend_from_slice(&w.to_le_bytes());
    blob.extend_from_slice(&h.to_le_bytes());
    blob.extend_from_slice(rgba);
    blob
}

/// A texture's bake on `platform`: the format it takes there, and on a
/// PC bake its BCn file and 3DS preview.
struct BakedTexture {
    format: String,
    preview_3ds: Option<String>,
    n64_format: Option<String>,
    compressed: Option<String>,
    /// The file that is the whole sprite, in the master's place
    /// ([`Blocks::Alone`]).
    blocks: Option<String>,
    ktx2: Option<String>,
    changed: bool,
}

/// A master's width, height and RGBA8 pixels.
type Pixels<'a> = (u32, u32, &'a [u8]);

/// A texture's master, and the consoles' own where theirs differ.
struct Masters<'a> {
    main: Pixels<'a>,
    /// The N64's, when it overrides the master or carries a painted light.
    n64: Option<Pixels<'a>>,
    /// The master with the 3DS's painted light (the same size).
    n3ds: Option<&'a [u8]>,
}

fn bake_texture(
    session: &Session,
    id: u32,
    logical: &str,
    (platform, opts): (Platform, BakeOptions),
    // What the texture is, and its mipmap chain (Bongo-Kart #178): the
    // BCn file and the KTX2 then carry the chain (the consoles ignore it).
    (source, chain): (crate::texture::Source, Option<MipAlpha>),
    settings: &dyn Fn(Platform) -> crate::texture::TextureSettings,
    masters: Masters<'_>,
) -> Result<BakedTexture, String> {
    let (w, h, rgba) = masters.main;
    let choose = |p: Platform, rgba: &[u8]| {
        crate::texture::choose(p, logical, source, &settings(p), w, h, rgba)
    };
    let choice = choose(platform, rgba)?;
    let mut t = BakedTexture {
        format: choice.format,
        preview_3ds: None,
        n64_format: None,
        compressed: None,
        blocks: None,
        ktx2: None,
        changed: false,
    };
    if platform == Platform::Web {
        // The Web's KTX2 beside the master (the browser loads one of the
        // two: `xtask/src/web.rs` packs the KTX2 when there is one).
        if let Some(mode) = crate::texture::Ktx2Mode::parse(&t.format) {
            let file = format!("{id:08x}.ktx2");
            let e = match chain {
                Some(a) => crate::texture::ktx2::encode_mipmapped(mode, w, h, rgba, a)?,
                None => crate::texture::ktx2::encode_cached(mode, w, h, rgba)?,
            };
            t.changed |= session.write(&file, &e.ktx2)?;
            t.ktx2 = Some(file);
        }
        return Ok(t);
    }
    if platform != Platform::Pc {
        return Ok(t);
    }
    // The N64's format too (GitHub #125): strict mode on the N64 profile
    // checks TMEM by it. A texture the N64 can't take has none (strict
    // mode then assumes 16-bit texels, as before).
    if opts.n64_format {
        let (nw, nh, npx) = masters.n64.unwrap_or((w, h, rgba));
        t.n64_format = crate::texture::choose(
            Platform::N64,
            logical,
            source,
            &settings(Platform::N64),
            nw,
            nh,
            npx,
        )
        .ok()
        .map(|c| c.format);
    }
    if let Some(bc) = crate::texture::BcFormat::parse(&t.format)
        && opts.blocks != Blocks::Out
    {
        let file = format!("{id:08x}.bc");
        let blocks = match chain {
            Some(a) => bc.encode_chain(w, h, rgba, a),
            None => bc.encode(w, h, rgba),
        };
        if opts.blocks == Blocks::Beside {
            let mut blob = BESIDE_MASTER.to_vec();
            for v in [w, h, bc.code()] {
                blob.extend_from_slice(&v.to_le_bytes());
            }
            blob.extend_from_slice(&blocks);
            t.changed |= session.write(&file, &blob)?;
            t.compressed = Some(file);
        } else {
            let sprite = BlockSprite {
                width: w,
                height: h,
                format: bc,
                traits: Traits {
                    chain,
                    alpha: trino_core::SpriteAlpha::of_rgba(rgba),
                },
                blocks: &blocks,
            };
            t.changed |= session.write(&file, &sprite.write())?;
            t.blocks = Some(file);
        }
    }
    // The 3DS format is decided on the PC too, so a bad one fails here
    // before a console build, and the 3DS profile draws its result.
    if opts.preview_3ds {
        let rgba = masters.n3ds.unwrap_or(rgba);
        let n3ds = crate::texture::N3dsFormat::parse(&choose(Platform::N3ds, rgba)?.format)
            .expect("a 3DS format");
        if n3ds != crate::texture::N3dsFormat::Rgba8 || masters.n3ds.is_some() {
            let file = format!("{id:08x}.3ds.sprite");
            t.changed |= session.write(&file, &tspr(w, h, &n3ds.preview(w, h, rgba)))?;
            t.preview_3ds = Some(file);
        }
    }
    Ok(t)
}

/// A blob the bake wrote: every loader gives it by its handle.
fn blob_entry(logical: String, file: String, format: &str, changed: bool) -> BakedEntry {
    BakedEntry {
        id: asset_id(&logical),
        logical,
        kind: "blob",
        file,
        format: format.into(),
        preview_3ds: None,
        n64_format: None,
        compressed: None,
        ktx2: None,
        graded: None,
        graded_3ds: None,
        changed,
        groups: Vec::new(),
        follows: None,
        of: None,
    }
}

/// One `[palettes.*]`: its layers (`TBCS` or KTX2) and its `TPAL`.
fn bake_palette(
    session: &Session,
    (assets_root, platform, threads): (&Path, Platform, u32),
    manifest: &Manifest,
    (logical, decl): (&str, &crate::manifest::PaletteDecl),
    by_id: &mut BTreeMap<u32, String>,
) -> Result<Vec<BakedEntry>, String> {
    use crate::palette;
    let inputs = || palette::inputs(assets_root, manifest, platform, logical);
    let settings = (
        &decl.file,
        palette::sprite_files(assets_root, manifest, logical),
    );
    let (def, _) = palette::load_def(assets_root, manifest, logical)?;
    let indices: Vec<u8> = def.by_index().into_iter().map(|e| e.index).collect();
    let layers = ["color", "maps"].into_iter().flat_map(|a| {
        let indices = indices.iter();
        indices.map(move |&i| palette::layer_name(logical, a, i))
    });
    let dirt = def.dirt.as_ref().map(|_| palette::dirt_name(logical));
    for name in std::iter::once(logical.to_string())
        .chain(layers)
        .chain(dirt)
    {
        if let Some(other) = by_id.insert(asset_id(&name), name.clone())
            && other != name
        {
            return Err(format!("hash collision between `{other}` and `{name}`"));
        }
    }
    let unit = session.unit(logical, &settings, inputs, || {
        let how = (platform, threads);
        let blobs = palette::bake_blobs(assets_root, manifest, how, logical, &def)?;
        let mut entries = Vec::with_capacity(blobs.len());
        for b in blobs {
            let file = format!("{:08x}.blob", asset_id(&b.logical));
            let changed = session.write(&file, &b.bytes)?;
            entries.push(blob_entry(b.logical, file, b.format, changed));
        }
        Ok(UnitBake {
            entries,
            bounds: None,
            submeshes: 0,
            lod_error: None,
            tris: 0,
            extra: Vec::new(),
        })
    })?;
    Ok(unit.entries)
}

pub fn decode_png(path: &Path) -> Result<(u32, u32, Vec<u8>), String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    decode_png_bytes(&bytes, path.display())
}

/// [`decode_png`] of bytes already read; `path` names them in an error.
pub(crate) fn decode_png_bytes(
    bytes: &[u8],
    path: impl std::fmt::Display,
) -> Result<(u32, u32, Vec<u8>), String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    // Palette (an N64 override keeps its CI palette as an indexed PNG),
    // low-bit gray and 16-bit masters all come out 8 bits a channel.
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().map_err(|e| format!("{path}: {e}"))?;
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| format!("{path}: image too large"))?;
    let mut buf = vec![0; size];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("{path}: {e}"))?;
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|&v| [v, v, v, 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|&[v, a]| [v, v, v, a])
            .collect(),
        other => {
            return Err(format!("{path}: unsupported PNG color type {other:?}"));
        }
    };
    Ok((info.width, info.height, rgba))
}

/// A sound master as the audio bake takes it: a WAV (mono or stereo, both
/// its channels and their average kept) or an Ogg Vorbis file (`.ogg`, whose bytes the PC and
/// the Web ship as they are: [`crate::audio::encode`]).
pub fn decode_master(path: &Path) -> Result<crate::audio::Master, String> {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("ogg"))
    {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        return crate::audio::Master::from_ogg(bytes)
            .map_err(|e| format!("{}: {e}", path.display()));
    }
    let (rate, channels, samples) = decode_wav(path)?;
    Ok(match channels {
        2 => crate::audio::Master::from_stereo(rate, samples),
        _ => crate::audio::Master::new(rate, samples),
    })
}

/// `(rate, channels, interleaved samples)` of a WAV.
fn decode_wav(path: &Path) -> Result<(u32, u16, Vec<f32>), String> {
    let mut reader =
        hound::WavReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let spec = reader.spec();
    if spec.channels > 2 {
        return Err(format!(
            "{}: {} channels not supported (mono/stereo only)",
            path.display(),
            spec.channels
        ));
    }
    let samples: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => reader
            .samples::<f32>()
            .collect::<Result<_, _>>()
            .map_err(|e| format!("{}: {e}", path.display()))?,
        hound::SampleFormat::Int => {
            let max = (1i64 << (spec.bits_per_sample - 1)) as f32;
            reader
                .samples::<i32>()
                .map(|s| s.map(|v| v as f32 / max))
                .collect::<Result<_, _>>()
                .map_err(|e| format!("{}: {e}", path.display()))?
        }
    };
    Ok((spec.sample_rate, spec.channels, samples))
}

/// Returns Ok(true) if the file was (re)written, Ok(false) if identical.
///
/// The file is replaced whole: a running game loads baked files at any time,
/// and takes no turn at the folder ([`crate::record::turn`]) that would hold
/// a frame for as long as a bake takes.
pub(crate) fn write_if_changed(path: &Path, bytes: &[u8]) -> Result<bool, String> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    if let Ok(existing) = std::fs::read(path)
        && existing == bytes
    {
        return Ok(false);
    }
    // (A name of its own: two entries may share a file, on two threads.)
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let mut part = path.as_os_str().to_owned();
    part.push(format!(".{}-{n}.part", std::process::id()));
    let part = std::path::PathBuf::from(part);
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    // (A full disk is an error, and the old file stays: written in place it
    // would be cut.)
    if let Err(e) = std::fs::write(&part, bytes) {
        let _ = std::fs::remove_file(&part);
        return Err(failed(e));
    }
    if let Ok(old) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&part, old.permissions());
    }
    if std::fs::rename(&part, path).is_err() {
        // Where the system does not replace a file someone reads.
        let _ = std::fs::remove_file(&part);
        std::fs::write(path, bytes).map_err(failed)?;
    }
    Ok(true)
}
