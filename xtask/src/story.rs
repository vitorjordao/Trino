//! `cargo xtask story <check|shot|play>` (issue #380): the loop for story
//! scenes (`stories/*.story.ron`), for people, agents and CI.
//!
//! - `story check [name..] [--platform p] [--json]` fails on a missing image,
//!   voice, music, font or string (naming the panel and language), a caption
//!   that overflows at 200 % text, and reports each panel's texture memory on
//!   each console.
//! - `story shot <name> [--platform p] [--lang l] [--size WxH] [--panel n]
//!   [--at s] [--captions] [--reduce-motion] [--out x.png] [--json]` renders a
//!   contact sheet: every panel (or one) halfway through, as the target shows
//!   it; `--captions` is a player with captions on (voiced panels' subtitles).
//! - `story play <name> [--lang l]` plays it in a window;
//!   `--headless [--json]` runs the player without one and prints the
//!   timeline and the state hash.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::json;
use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::story::{self as pipeline, Checked};
use trino_core::story::{Story, StoryButtons, StoryEnv, StoryEvent, StoryPlayer, StoryState};
use trino_core::ui::UiStrings;
use trino_core::{
    AccessSettings, Audio, CaptionMode, Color, Family, FontId, LangId, MusicId, Platform, Renderer,
    SoundId, SpriteId, StateHasher,
};
use trino_render_wgpu::PcRenderer;
use trino_scene::story::StoryDef;

use crate::project::Project;
use crate::ui_render;

const USAGE: &str = "xtask: usage:\n  \
    cargo xtask story check [name..] [--platform n64|3ds|pc|web] [--json]\n  \
    cargo xtask story shot <name> [--platform p] [--lang l] [--size WxH] [--panel n] [--at s] \
    [--captions] \
    [--reduce-motion] [--out <file.png>] [--json]\n  \
    cargo xtask story play <name> [--lang l] [--headless] [--json]";

pub fn run(project: &Project, args: &[&str]) -> ExitCode {
    let mut args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let json = crate::web::take_flag(&mut args, "--json");
    let opts = match Opts::take(&mut args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("xtask: {e}\n{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let rest: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match rest.as_slice() {
        ["check", names @ ..] => check(project, names, &opts, json),
        ["shot", name] => shot(project, name, &opts, json),
        ["play", name] => play(project, name, &opts, json),
        _ => Err(USAGE.to_string()),
    };
    match result {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            if json {
                println!("{}", json!({ "error": e }));
            } else {
                eprintln!("{e}");
            }
            ExitCode::FAILURE
        }
    }
}

struct Opts {
    platform: Option<Family>,
    lang: Option<String>,
    size: Option<(u32, u32)>,
    panel: Option<usize>,
    at: Option<f32>,
    reduce_motion: bool,
    captions: bool,
    headless: bool,
    out: Option<PathBuf>,
}

impl Opts {
    fn take(args: &mut Vec<String>) -> Result<Opts, String> {
        let platform = match crate::web::take_value(args, "--platform")? {
            Some(p) => Some(
                crate::ui::family(&p)
                    .ok_or(format!("--platform {p}: needs n64, 3ds, pc or web"))?,
            ),
            None => None,
        };
        let size = match crate::web::take_value(args, "--size")? {
            Some(s) => {
                let parse = |v: &str| v.parse::<u32>().ok().filter(|v| (16..=8192).contains(v));
                let (w, h) = s.split_once('x').ok_or("--size needs WxH (1280x720)")?;
                Some(
                    parse(w)
                        .zip(parse(h))
                        .ok_or("--size needs WxH between 16 and 8192")?,
                )
            }
            None => None,
        };
        let panel = match crate::web::take_value(args, "--panel")? {
            Some(s) => Some(
                s.parse::<usize>()
                    .ok()
                    .filter(|n| *n >= 1)
                    .ok_or("--panel needs a number from 1")?,
            ),
            None => None,
        };
        let at = match crate::web::take_value(args, "--at")? {
            Some(s) => Some(
                s.parse::<f32>()
                    .ok()
                    .filter(|v| *v >= 0.0)
                    .ok_or("--at needs seconds")?,
            ),
            None => None,
        };
        Ok(Opts {
            platform,
            size,
            panel,
            at,
            lang: crate::web::take_value(args, "--lang")?,
            reduce_motion: crate::web::take_flag(args, "--reduce-motion"),
            captions: crate::web::take_flag(args, "--captions"),
            headless: crate::web::take_flag(args, "--headless"),
            out: crate::web::take_value(args, "--out")?.map(PathBuf::from),
        })
    }
}

/// `lamplighter` → `<root>/stories/lamplighter.story.ron`; a path stays one.
pub(crate) fn story_path(root: &Path, name: &str) -> PathBuf {
    if name.ends_with(".ron") {
        let p = PathBuf::from(name);
        if p.is_file() || p.is_absolute() {
            p
        } else {
            root.join(p)
        }
    } else {
        root.join(trino_scene::story::STORY_DIR)
            .join(format!("{name}.story.ron"))
    }
}

/// The project a story file belongs to: the folder holding its `stories/`
/// and an `assets/manifest.toml`, else `root`.
fn root_of(root: &Path, file: &Path) -> PathBuf {
    let dir = file
        .parent()
        .filter(|d| d.file_name().is_some_and(|n| n == "stories"));
    match dir.and_then(Path::parent) {
        Some(p) if p.join("assets/manifest.toml").is_file() => p.to_path_buf(),
        _ => root.to_path_buf(),
    }
}

fn check(project: &Project, names: &[&str], opts: &Opts, json: bool) -> Result<bool, String> {
    let root = &project.root;
    let files: Vec<PathBuf> = if names.is_empty() {
        trino_scene::story::story_files(root)
    } else {
        names.iter().map(|n| story_path(root, n)).collect()
    };
    let platforms: Vec<_> = match opts.platform {
        Some(f) => vec![ui_render::pipeline_platform(f)],
        None => crate::ui::families(project)
            .into_iter()
            .map(ui_render::pipeline_platform)
            .collect(),
    };
    let mut checked: Vec<(String, Checked)> = Vec::new();
    for file in &files {
        if !file.is_file() {
            return Err(format!("no story at {}", file.display()));
        }
        let froot = root_of(root, file);
        let manifest = crate::ui::manifest(&froot)?;
        let c = pipeline::check(&froot, &manifest, file, &platforms);
        let shown = file.strip_prefix(root).unwrap_or(file);
        checked.push((shown.display().to_string(), c));
    }
    let errors: usize = checked.iter().map(|(_, c)| c.errors()).sum();
    let warnings: usize = checked
        .iter()
        .map(|(_, c)| c.issues.len() - c.errors())
        .sum();
    if json {
        let stories: Vec<_> = checked
            .iter()
            .map(|(file, c)| {
                let memory: serde_json::Map<String, serde_json::Value> = c
                    .memory
                    .iter()
                    .map(|(p, bytes)| (pipeline::key(*p).to_string(), json!(bytes)))
                    .collect();
                let issues: Vec<_> = c
                    .issues
                    .iter()
                    .map(|i| {
                        json!({
                            "level": if i.warning { "warning" } else { "error" },
                            "message": i.message,
                        })
                    })
                    .collect();
                json!({
                    "file": file,
                    "name": c.name,
                    "panels": c.panels,
                    "seconds": c.seconds,
                    "issues": issues,
                    "texture_bytes": memory,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "stories": stories,
                "errors": errors,
                "warnings": warnings,
            }))
            .unwrap()
        );
    } else if files.is_empty() {
        println!(
            "story check: no stories in {}",
            root.join("stories").display()
        );
    } else {
        for (file, c) in &checked {
            println!("{file}: {} panel(s), {:.2} s", c.panels, c.seconds);
            for i in &c.issues {
                println!("  {i}");
            }
            for (platform, bytes) in &c.memory {
                let each: Vec<String> = bytes
                    .iter()
                    .map(|b| format!("{:.1} KB", *b as f64 / 1024.0))
                    .collect();
                println!(
                    "  {} texture memory per panel: {}",
                    pipeline::key(*platform),
                    each.join(", ")
                );
            }
        }
        println!(
            "story check: {} story(ies): {errors} error(s), {warnings} warning(s)",
            files.len()
        );
    }
    Ok(errors == 0)
}

/// A platform with no devices: no asset groups (every one reads as ready).
struct NoPlatform;

impl Platform for NoPlatform {
    fn now_micros(&self) -> u64 {
        0
    }
    fn log(&self, _: &str) {}
}

struct Mute;

impl Audio for Mute {
    fn play_sound(&mut self, _: SoundId) {}
    fn play_music(&mut self, _: MusicId, _: bool) {}
    fn stop_music(&mut self) {}
    fn set_master_volume(&mut self, _: f32) {}
}

/// One frame of the player at 60 Hz with no buttons.
fn step(player: &mut StoryPlayer, story: &Story<'_>, env: &StoryEnv<'_>) -> StoryEvent {
    player.update(
        story,
        &mut NoPlatform,
        &mut Mute,
        StoryButtons::default(),
        env,
        1.0 / 60.0,
    )
}

/// A story loaded for a target: its blob, manifest and texts.
struct Loaded {
    root: PathBuf,
    manifest: Manifest,
    def: StoryDef,
    bytes: Vec<u8>,
    langs: trino_scene::i18n::Langs,
    lang: String,
}

fn load(
    project: &Project,
    name: &str,
    family: Family,
    lang: Option<&str>,
) -> Result<Loaded, String> {
    let path = story_path(&project.root, name);
    let def = StoryDef::load(&path)?;
    let root = root_of(&project.root, &path);
    let manifest = crate::ui::manifest(&root)?;
    let platform = ui_render::pipeline_platform(family);
    let (_, bytes) = pipeline::bake_one(&root, &manifest, platform, &path)?;
    let langs = trino_asset_pipeline::ui::langs(&root)?;
    let langs = trino_asset_pipeline::i18n::with_remaps(langs, &manifest, platform);
    let lang = match lang {
        Some(l) if langs.tables.contains_key(l) => l.to_string(),
        Some(l) => {
            return Err(format!(
                "--lang {l}: no assets/i18n/{l}.ron (have: {})",
                langs.names().join(", ")
            ));
        }
        None => langs.default_lang().unwrap_or_default().to_string(),
    };
    Ok(Loaded {
        root,
        manifest,
        def,
        bytes,
        langs,
        lang,
    })
}

/// Upload the fonts and every layer of the story.
fn upload(r: &mut PcRenderer, l: &Loaded, family: Family) -> Result<(), String> {
    let platform = ui_render::pipeline_platform(family);
    for p in pipeline::pictures(&l.root, &l.manifest, &l.def, platform)? {
        let id = trino_core::asset_id(&p.logical);
        r.upload_sprite(SpriteId(id), p.width, p.height, &p.rgba);
        if let Some(table) = p.font {
            r.upload_font(FontId(id), table);
        }
    }
    Ok(())
}

fn shot(project: &Project, name: &str, opts: &Opts, json: bool) -> Result<bool, String> {
    let family = opts.platform.unwrap_or(Family::Pc);
    let l = load(project, name, family, opts.lang.as_deref())?;
    let story = Story::parse(&l.bytes).map_err(|e| format!("the baked story: {e:?}"))?;
    let strings = l.langs.strings(&l.lang);
    let mut r = pollster::block_on(PcRenderer::new_headless(ui_render::profile(family)))
        .map_err(|e| format!("no GPU renderer: {e}"))?;
    if matches!(family, Family::Pc | Family::Web) {
        let (w, h) = opts.size.unwrap_or((640, 360));
        r.set_internal_size(w, h);
    }
    upload(&mut r, &l, family)?;
    let access = AccessSettings {
        reduce_motion: opts.reduce_motion,
        captions: if opts.captions {
            CaptionMode::All
        } else {
            CaptionMode::Off
        },
        ..AccessSettings::default()
    };
    let env = StoryEnv::new(&strings, LangId::new(&l.lang), access);
    let panels: Vec<usize> = match opts.panel {
        Some(n) if n <= story.panels as usize => vec![n - 1],
        Some(n) => return Err(format!("--panel {n}: the story has {}", story.panels)),
        None => (0..story.panels as usize).collect(),
    };
    let mut shots = Vec::new();
    for &i in &panels {
        let length = pipeline::preview_seconds(&story.panel(i));
        let at = opts.at.unwrap_or(length * 0.5);
        if at > story.panel(i).seconds && story.panel(i).hold != trino_core::story::Hold::Input {
            return Err(format!("--at {at}: panel {} is shorter", i + 1));
        }
        let mut player = StoryPlayer::new();
        player.seek(i as u8, at);
        // One frame of no time: the panel is loaded and playing.
        player.update(
            &story,
            &mut NoPlatform,
            &mut Mute,
            StoryButtons::default(),
            &env,
            0.0,
        );
        r.begin_frame(Color::BLACK);
        player.draw(&mut r, &story, &env);
        r.end_frame();
        shots.push(ui_render::frame(&mut r));
    }
    let (w, h) = (shots[0].0, shots[0].1);
    let columns = shots.len().min(3) as u32;
    let rows = (shots.len() as u32).div_ceil(columns);
    const GAP: u32 = 4;
    let width = columns * w + (columns - 1) * GAP;
    let height = rows * h + (rows - 1) * GAP;
    let mut sheet = [0u8, 0, 0, 255].repeat((width * height) as usize);
    for (k, (_, _, rgba)) in shots.iter().enumerate() {
        let (x, y) = (
            k as u32 % columns * (w + GAP),
            k as u32 / columns * (h + GAP),
        );
        for row in 0..h {
            let from = (row * w * 4) as usize;
            let to = (((y + row) * width + x) * 4) as usize;
            sheet[to..to + (w * 4) as usize].copy_from_slice(&rgba[from..from + (w * 4) as usize]);
        }
    }
    let out = opts.out.clone().unwrap_or_else(|| {
        l.root.join("target").join("story").join(format!(
            "{}-{}-{}.png",
            l.def.name,
            family.key(),
            l.lang
        ))
    });
    ui_render::write_png(&out, width, height, &sheet)?;
    if json {
        println!(
            "{}",
            json!({
                "story": l.def.name,
                "platform": family.key(),
                "lang": l.lang,
                "panels": panels.len(),
                "out": out.display().to_string(),
                "width": width,
                "height": height,
            })
        );
    } else {
        println!(
            "story shot: {} on {} ({}, {} panel(s), {width}x{height}) -> {}",
            l.def.name,
            family.key(),
            l.lang,
            panels.len(),
            out.display()
        );
    }
    Ok(true)
}

fn play(project: &Project, name: &str, opts: &Opts, json: bool) -> Result<bool, String> {
    if !opts.headless {
        let path = story_path(&project.root, name);
        let def = StoryDef::load(&path)?;
        // The engine's PC app plays the story of whatever folder it runs in,
        // an external project's too.
        let mut cmd = std::process::Command::new(crate::cargo_bin());
        cmd.current_dir(root_of(&project.root, &path))
            .args(["run", "-p", "trino-app-pc", "--manifest-path"])
            .arg(crate::project::engine_root().join("Cargo.toml"))
            .env("TRINO_STORY", &def.name);
        if let Some(l) = &opts.lang {
            cmd.env("TRINO_LANG", l);
        }
        if json {
            // Cargo's and the game's lines go with the other messages.
            cmd.stdout(std::io::stderr());
        }
        let status = cmd.status().map_err(|e| format!("cargo run: {e}"))?;
        if json {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "story": def.name,
                    "played": status.success(),
                }))
                .unwrap()
            );
        }
        return Ok(status.success());
    }
    let family = opts.platform.unwrap_or(Family::Pc);
    let l = load(project, name, family, opts.lang.as_deref())?;
    let story = Story::parse(&l.bytes).map_err(|e| format!("the baked story: {e:?}"))?;
    let strings = l.langs.strings(&l.lang);
    let env = StoryEnv::new(&strings, LangId::new(&l.lang), AccessSettings::default());
    let mut player = StoryPlayer::new();
    player.start(None);
    let mut starts: Vec<(u8, u32)> = Vec::new();
    let mut hash = StateHasher::new();
    let mut frame = 0u32;
    let mut waits = false;
    while !player.is_done() && frame < 60 * 3600 {
        let event = step(&mut player, &story, &env);
        player.state_hash(&mut hash);
        frame += 1;
        if let StoryEvent::Panel(n) = event {
            starts.push((n, frame));
        }
        // A panel that waits for A never ends by itself.
        let panel = story.panel(player.panel() as usize);
        if player.state() == StoryState::Playing
            && panel.hold == trino_core::story::Hold::Input
            && player.time() >= panel.seconds.max(trino_core::story::ADVANCE_GRACE)
        {
            waits = true;
            break;
        }
    }
    let panels: Vec<_> = starts
        .iter()
        .map(|&(n, frame)| {
            let p = story.panel(n as usize);
            json!({
                "panel": n + 1,
                "frame": frame,
                "seconds": p.seconds,
                "text": strings.get(p.text).unwrap_or(p.text),
            })
        })
        .collect();
    let hash = format!("{:016x}", hash.value());
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "story": l.def.name,
                "platform": family.key(),
                "lang": l.lang,
                "frames": frame,
                "waits_for_input": waits,
                "hash": hash,
                "panels": panels,
            }))
            .unwrap()
        );
    } else {
        for p in &panels {
            println!(
                "panel {} at frame {:>5}, {:.2} s: {}",
                p["panel"],
                p["frame"].as_u64().unwrap_or(0),
                p["seconds"].as_f64().unwrap_or(0.0),
                p["text"].as_str().unwrap_or("")
            );
        }
        println!(
            "story play: {} {} at frame {frame}, hash {hash}",
            l.def.name,
            if waits { "waits for A" } else { "ends" }
        );
    }
    Ok(true)
}
