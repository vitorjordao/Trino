//! The post stack's tools (issue #64, ADR 0033), text-first like the rest:
//!
//! - `lut neutral [--size N] [--out x.png] [--json]`: the identity LUT as a
//!   strip PNG (`n²×n`), the file an artist grades in any image tool
//!   (default 32, `assets/shared/luts/neutral.png`).
//! - `lut inspect <file|luts/name> [--json]`: its size, how far it moves
//!   colors (the largest change against the identity) and a few samples.
//! - `post check [dir] [--json]` (`dir`: another project folder): every `[luts.*]` master bakes; every LUT a
//!   model, sprite or scene names is declared; a scene with `bake_grading`
//!   names a grading; the models a graded scene draws are graded by the
//!   same LUT (else the consoles' mood differs from the PC's). Non-zero
//!   exit on errors (mismatches are warnings).
//! - `scene shot <scene.ron> [--platform pc|n64|3ds|web] [--post game|on|off|bloom]
//!   [--view <view> [--range near,far] [--density px/m[,tolerance]]
//!   [--probe x,y]..] [--size WxH]
//!   [--out x.png] [--json]`: the scene rendered headless as
//!   that target shows it, its post stack as the flag says (`game`: the
//!   scene's), its glows drawn, the consoles' assets and environment
//!   graded as their bake grades them: before/after images. `--view` shows
//!   one thing its surfaces are made of instead (issue #362), and `--probe`
//!   reads the value under a pixel.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::json;
use trino_asset_pipeline::{Manifest, Platform};
use trino_core::{Color, DebugProbe, DebugView, Family, LodTag, Lut, LutId, ModelId, Renderer};
use trino_render_wgpu::{PcRenderer, PostView};
use trino_scene::level::{real_files, without_parts};

const LUT_USAGE: &str = "xtask: usage:\n  \
    cargo xtask lut neutral [--size 2..64] [--out <file.png>] [--json]\n  \
    cargo xtask lut inspect <file.png|file.cube|luts/name> [--json]";
const POST_USAGE: &str = "xtask: usage:\n  cargo xtask post check [dir] [--json]";
pub const SHOT_USAGE: &str = "xtask: usage:\n  \
    cargo xtask scene shot <scene.ron> [--platform pc|n64|3ds|web] \
    [--post game|on|off|bloom] [--view <view> [--range <near,far>] \
    [--density <px/m>[,<tolerance>]] [--probe <x,y>]..] \
    [--camera <entity>] [--time <seconds>] [--size WxH] [--out <file.png>] [--json]";

fn finish(result: Result<bool, String>, json: bool) -> ExitCode {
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

pub fn run_lut(root: &Path, args: &[&str]) -> ExitCode {
    let mut args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let json = crate::web::take_flag(&mut args, "--json");
    let result = (|| {
        let size = crate::web::take_value(&mut args, "--size")?;
        let out = crate::web::take_value(&mut args, "--out")?;
        let rest: Vec<&str> = args.iter().map(String::as_str).collect();
        match rest.as_slice() {
            ["neutral"] => neutral(root, size.as_deref(), out.as_deref(), json),
            ["inspect", what] => inspect(root, what, json),
            _ => Err(LUT_USAGE.to_string()),
        }
    })();
    finish(result, json)
}

fn neutral(root: &Path, size: Option<&str>, out: Option<&str>, json: bool) -> Result<bool, String> {
    let size: u8 = match size {
        None => 32,
        Some(s) => s
            .parse()
            .ok()
            .filter(|n| (trino_core::post::LUT_MIN..=trino_core::post::LUT_MAX).contains(n))
            .ok_or_else(|| format!("--size {s}: 2..=64 texels per axis"))?,
    };
    let blob = trino_asset_pipeline::lut::neutral(size);
    let lut = Lut::parse(&blob).map_err(|e| format!("{e:?}"))?;
    let (w, h, rgba) = trino_asset_pipeline::lut::to_strip(&lut);
    let out = out.map_or_else(
        || root.join("assets/shared/luts/neutral.png"),
        |o| root.join(o),
    );
    crate::ui_render::write_png(&out, w, h, &rgba)?;
    if json {
        println!(
            "{}",
            json!({ "out": out.display().to_string(), "size": size, "width": w, "height": h })
        );
    } else {
        println!(
            "wrote {} ({w}x{h}: {size} slices of blue, red along x, green down y)",
            out.display()
        );
    }
    Ok(true)
}

fn manifest(root: &Path) -> Result<Manifest, String> {
    Manifest::load(&root.join("assets/manifest.toml"))
}

/// A LUT blob from a master file or a manifest name.
fn lut_bytes(root: &Path, what: &str) -> Result<Vec<u8>, String> {
    if what.starts_with("luts/") && !Path::new(what).exists() {
        let m = manifest(root)?;
        return m.lut_blob(&root.join("assets"), Platform::Pc, what);
    }
    let p = PathBuf::from(what);
    let p = if p.is_absolute() || p.exists() {
        p
    } else {
        root.join(p)
    };
    trino_asset_pipeline::lut::bake(&p)
}

fn inspect(root: &Path, what: &str, json: bool) -> Result<bool, String> {
    let blob = lut_bytes(root, what)?;
    let lut = Lut::parse(&blob).map_err(|e| format!("{what}: {e:?}"))?;
    // How far it moves colors: the largest change over a 17³ grid.
    let mut moved = 0u8;
    for b in 0..17u32 {
        for g in 0..17u32 {
            for r in 0..17u32 {
                let c = Color::rgb(
                    (r * 255 / 16) as u8,
                    (g * 255 / 16) as u8,
                    (b * 255 / 16) as u8,
                );
                let o = lut.apply_color(c);
                moved = moved
                    .max(o.r.abs_diff(c.r))
                    .max(o.g.abs_diff(c.g))
                    .max(o.b.abs_diff(c.b));
            }
        }
    }
    let samples: Vec<([u8; 3], [u8; 3])> = [
        [0u8, 0, 0],
        [255, 255, 255],
        [128, 128, 128],
        [200, 60, 20],
        [30, 120, 220],
        [90, 200, 120],
    ]
    .into_iter()
    .map(|c| {
        let o = lut.apply_color(Color::rgb(c[0], c[1], c[2]));
        (c, [o.r, o.g, o.b])
    })
    .collect();
    if json {
        println!(
            "{}",
            json!({
                "lut": what,
                "size": lut.size(),
                "bytes": blob.len(),
                "identity": moved <= 1,
                "max_change": moved,
                "samples": samples.iter().map(|(a, b)| json!({ "in": a, "out": b })).collect::<Vec<_>>(),
            })
        );
    } else {
        println!(
            "{what}: {}³ texels, {} bytes as TLUT, largest change {moved}/255{}",
            lut.size(),
            blob.len(),
            if moved <= 1 { " (the identity)" } else { "" }
        );
        for (a, b) in samples {
            println!("  {a:?} -> {b:?}");
        }
    }
    Ok(true)
}

pub fn run_post(root: &Path, args: &[&str]) -> ExitCode {
    let mut args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let json = crate::web::take_flag(&mut args, "--json");
    let rest: Vec<&str> = args.iter().map(String::as_str).collect();
    let result = match rest.as_slice() {
        ["check"] => check(root, json),
        ["check", dir] => check(&root.join(dir), json),
        _ => Err(POST_USAGE.to_string()),
    };
    finish(result, json)
}

/// One `post check` finding.
struct Finding {
    error: bool,
    what: String,
    message: String,
}

fn check(root: &Path, json: bool) -> Result<bool, String> {
    let m = manifest(root)?;
    let assets = root.join("assets");
    let mut found: Vec<Finding> = Vec::new();
    let mut add = |error: bool, what: String, message: String| {
        found.push(Finding {
            error,
            what,
            message,
        })
    };
    let mut luts = Vec::new();
    for name in m.luts.keys() {
        let logical = format!("luts/{name}");
        for platform in [Platform::Pc, Platform::Web, Platform::N64, Platform::N3ds] {
            match m.lut_blob(&assets, platform, &logical) {
                Ok(b) => {
                    if platform == Platform::Pc {
                        let size = Lut::parse(&b).map(|l| l.size()).unwrap_or(0);
                        luts.push(json!({ "lut": logical, "size": size, "bytes": b.len() }));
                        if size < 16 {
                            add(
                                false,
                                logical.clone(),
                                format!(
                                    "{size}³ texels: grades with visible steps below 16 \
                                     (32 is the usual)"
                                ),
                            );
                        }
                    }
                }
                Err(e) => add(true, logical.clone(), format!("{}: {e}", platform.key())),
            }
        }
    }
    // Scenes: their grading is declared, `bake_grading` has one, and the
    // models they draw are graded the same for the consoles.
    let lib = trino_scene::Library::load(root);
    let declared = |l: &str| {
        l.strip_prefix("luts/")
            .is_some_and(|n| m.luts.contains_key(n))
    };
    let mut scenes: Vec<(String, PathBuf, bool)> = m
        .scenes
        .iter()
        .map(|(n, d)| (format!("scenes/{n}"), root.join(&d.file), d.bake_grading))
        .collect();
    // (The manifest may call one `scenes/../scenes/x`: it is that scene.)
    let mut known: BTreeSet<Vec<PathBuf>> = scenes.iter().map(|(_, f, _)| real_files(f)).collect();
    if let Ok(dir) = std::fs::read_dir(root.join("scenes")) {
        let files = dir.flatten().map(|e| e.path());
        let mut files: Vec<PathBuf> = files
            .filter(|p| p.to_string_lossy().ends_with(".scene.ron"))
            .collect();
        files.sort();
        files.retain(|p| known.insert(real_files(p)));
        scenes.extend(
            files
                .into_iter()
                .map(|p| (p.display().to_string(), p, false)),
        );
    }
    // (The environment of a level's part is for when it is opened alone, or
    // baked alone: when the manifest names it.)
    let files = scenes.iter().map(|(_, f, _)| f.clone()).collect();
    let whole: BTreeSet<PathBuf> = without_parts(files).into_iter().collect();
    let mut named = m.scenes.len();
    scenes.retain(|(_, f, _)| {
        let declared = named > 0;
        named = named.saturating_sub(1);
        declared || whole.contains(f)
    });
    for (what, file, bake) in &scenes {
        let scene = match trino_scene::Scene::load(file) {
            Ok(s) => s,
            Err(e) => {
                add(true, what.clone(), e);
                continue;
            }
        };
        let grading = scene
            .environment
            .post
            .as_ref()
            .and_then(|p| p.grading.clone());
        if let Some(g) = &grading
            && !declared(g)
        {
            add(
                true,
                what.clone(),
                format!("post.grading `{g}` is not a LUT of the manifest"),
            );
        }
        if *bake && grading.is_none() {
            add(
                true,
                what.clone(),
                "bake_grading needs `environment.post.grading`".into(),
            );
        }
        if let (true, Some(g)) = (*bake, &grading) {
            let r = trino_scene::resolve_for(&scene, &lib, 0.0, trino_scene::Target::N64);
            let mut models: Vec<String> = r
                .items
                .iter()
                .filter_map(|i| i.model.as_ref().map(|(_, l)| l.clone()))
                .collect();
            models.sort();
            models.dedup();
            for logical in models {
                let decl = logical
                    .strip_prefix("models/")
                    .and_then(|n| m.models.get(n));
                let theirs = decl.and_then(|d| d.grading.as_deref());
                if theirs != Some(g.as_str()) {
                    add(
                        false,
                        what.clone(),
                        format!(
                            "draws `{logical}`, graded {} on the consoles, not `{g}`: its \
                             colors keep another mood there",
                            theirs.map_or("by no LUT".to_string(), |t| format!("by `{t}`"))
                        ),
                    );
                }
            }
        }
    }
    let errors = found.iter().filter(|f| f.error).count();
    let warnings = found.len() - errors;
    if json {
        println!(
            "{}",
            json!({
                "ok": errors == 0,
                "luts": luts,
                "errors": errors,
                "warnings": warnings,
                "findings": found.iter().map(|f| json!({
                    "level": if f.error { "error" } else { "warning" },
                    "asset": f.what,
                    "message": f.message,
                })).collect::<Vec<_>>(),
            })
        );
    } else {
        for f in &found {
            let level = if f.error { "error" } else { "warning" };
            println!("{level}: {}: {}", f.what, f.message);
        }
        println!(
            "post check: {} LUT(s), {} scene(s): {errors} error(s), {warnings} warning(s)",
            m.luts.len(),
            scenes.len()
        );
    }
    Ok(errors == 0)
}

pub fn family_of(s: &str) -> Result<Family, String> {
    match s {
        "pc" => Ok(Family::Pc),
        "web" => Ok(Family::Web),
        "n64" => Ok(Family::N64),
        "3ds" | "n3ds" => Ok(Family::N3ds),
        other => Err(format!("--platform {other}: pc, web, n64 or 3ds")),
    }
}

/// `scene shot`.
pub fn scene_shot_cmd(root: &Path, args: &[&str]) -> ExitCode {
    let mut args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let json = crate::web::take_flag(&mut args, "--json");
    let result = (|| {
        let family = match crate::web::take_value(&mut args, "--platform")? {
            Some(p) => family_of(&p)?,
            None => Family::Pc,
        };
        let view = match crate::web::take_value(&mut args, "--post")? {
            None => PostView::Game,
            Some(v) => {
                PostView::parse(&v).ok_or_else(|| format!("--post {v}: game, on, off or bloom"))?
            }
        };
        let look = Look {
            post: view,
            ..take_debug_view(&mut args)?
        };
        let size = match crate::web::take_value(&mut args, "--size")? {
            None => None,
            Some(s) => Some(
                s.split_once('x')
                    .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
                    .ok_or_else(|| format!("--size {s}: WxH"))?,
            ),
        };
        let out = crate::web::take_value(&mut args, "--out")?;
        let camera = crate::web::take_value(&mut args, "--camera")?;
        let time: f32 = match crate::web::take_value(&mut args, "--time")? {
            None => 0.0,
            Some(s) => s
                .parse::<f32>()
                .ok()
                .filter(|t| t.is_finite())
                .ok_or_else(|| format!("--time {s}: needs seconds"))?,
        };
        let [file] = args.as_slice() else {
            return Err(SHOT_USAGE.to_string());
        };
        let path = root.join(file);
        let from = camera.as_deref();
        let (w, h, rgba, stats) = shot(root, &path, family, &look, size, from, time)?;
        let stem = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(|n| n.trim_end_matches(".scene.ron").to_string())
            .unwrap_or_else(|| "scene".into());
        let out = out.map_or_else(
            || {
                let shows = match look.view {
                    DebugView::Off => format!("post-{}", view.key()),
                    v => format!("view-{}", v.key()),
                };
                root.join("target/post")
                    .join(format!("{stem}-{}-{shows}.png", family.key()))
            },
            |o| root.join(o),
        );
        crate::ui_render::write_png(&out, w, h, &rgba)?;
        if json {
            let mut said = json!({
                "scene": file,
                "platform": family.key(),
                "post": view.key(),
                "out": out.display().to_string(),
                "width": w,
                "height": h,
                "post_passes": stats.post_passes,
                "bloom_levels": stats.bloom_levels,
                "glows": stats.glows,
                "graded_models": stats.graded_models,
                "graded_environment": stats.graded_env,
                "bake": if stats.bake_skipped { "up to date" } else { "baked" },
            });
            if look.view.is_active() {
                said["view"] = json!(look.view.key());
                said["legend"] = look.legend(stats.density);
                if look.view == DebugView::Density {
                    said["target"] = json!(stats.density.0);
                    said["tolerance"] = json!(stats.density.1);
                }
                said["probes"] = look
                    .probes
                    .iter()
                    .zip(&stats.probes)
                    .map(probe_json)
                    .collect();
            }
            println!("{said}");
        } else {
            println!(
                "wrote {} ({w}x{h}; post passes {}, bloom levels {}, glows {}, graded models {}{})",
                out.display(),
                stats.post_passes,
                stats.bloom_levels,
                stats.glows,
                stats.graded_models,
                if stats.graded_env {
                    ", graded environment"
                } else {
                    ""
                }
            );
            if look.view.is_active() {
                println!("{}: {}", look.view.label(), look.view.description());
            }
            if look.view == DebugView::Density {
                let (target, tolerance) = stats.density;
                println!("target {target} px/m, ±{:.0} %", tolerance * 100.0);
            }
            for ((x, y), value) in look.probes.iter().zip(&stats.probes) {
                println!("  {x},{y}: {value}");
            }
        }
        Ok(true)
    })();
    finish(result, json)
}

/// What a shot shows of its scene.
#[derive(Clone, Debug, Default)]
pub struct Look {
    pub post: PostView,
    /// One thing the surfaces are made of in the picture's place (issue #362).
    pub view: DebugView,
    /// The meters the depth view spreads from white to black.
    pub range: Option<(f32, f32)>,
    /// The density view's target in texels per meter and tolerance
    /// (`--density`); the project's `[art]` without it.
    pub density: Option<(f32, f32)>,
    /// Pixels to read of the view.
    pub probes: Vec<(u32, u32)>,
}

impl From<PostView> for Look {
    fn from(post: PostView) -> Look {
        Look {
            post,
            ..Look::default()
        }
    }
}

impl Look {
    /// The view's colors with what each stands for.
    fn legend(&self, spread: (f32, f32)) -> serde_json::Value {
        let range = match self.view {
            DebugView::Density => spread,
            _ => self.range.unwrap_or(trino_core::debug_view::DEFAULT_RANGE),
        };
        let mut rows = Vec::new();
        trino_core::debug_view::legend(self.view, range, &mut |label, color| {
            rows.push(json!({ "label": label.to_string(), "color": color }));
        });
        rows.into()
    }
}

/// `--view <view> [--range near,far] [--density px/m[,tolerance]]
/// [--probe x,y]..`.
fn take_debug_view(args: &mut Vec<String>) -> Result<Look, String> {
    let mut look = Look::default();
    if let Some(v) = crate::web::take_value(args, "--view")? {
        look.view = DebugView::parse(&v).ok_or_else(|| {
            let names: Vec<_> = DebugView::all().map(DebugView::key).collect();
            format!("--view {v}: {}", names.join(", "))
        })?;
    }
    if let Some(r) = crate::web::take_value(args, "--range")? {
        let range = trino_render_wgpu::parse_view_range(&r);
        look.range = Some(range.ok_or_else(|| format!("--range {r}: <near,far> in meters"))?);
    }
    if let Some(d) = crate::web::take_value(args, "--density")? {
        let density = trino_render_wgpu::parse_view(&format!("density:{d}"));
        let asked = density.and_then(|d| d.1);
        look.density = Some(asked.ok_or_else(|| {
            format!("--density {d}: <px/m>[,<tolerance>], more than 0 and a share under 1")
        })?);
        if look.view != DebugView::Density {
            return Err("--density is the density view's target: say --view density".into());
        }
    }
    while let Some(p) = crate::web::take_value(args, "--probe")? {
        let at = p.split_once(',');
        let at = at.and_then(|(x, y)| Some((x.trim().parse().ok()?, y.trim().parse().ok()?)));
        look.probes
            .push(at.ok_or_else(|| format!("--probe {p}: <x,y> in pixels from the top left"))?);
    }
    if !look.view.is_active() && (look.range.is_some() || !look.probes.is_empty()) {
        return Err("--range and --probe read a debug view: say which with --view".into());
    }
    Ok(look)
}

/// A probed pixel: where, the value (`null` where nothing was drawn) and how
/// a person reads it.
fn probe_json((&(x, y), value): (&(u32, u32), &DebugProbe)) -> serde_json::Value {
    let number = match *value {
        DebugProbe::Background => serde_json::Value::Null,
        DebugProbe::Color(c) | DebugProbe::Normal(c) | DebugProbe::Masks(c) => json!(c),
        DebugProbe::Meters(v) | DebugProbe::Scalar(v) | DebugProbe::Edge(v) => json!(v),
        DebugProbe::Lod(slot) => json!(LodTag::slot_label(slot)),
        DebugProbe::Batch(n) | DebugProbe::Count(n) | DebugProbe::Steps(n) => json!(n),
        DebugProbe::Density(px) => json!(px),
    };
    json!({ "x": x, "y": y, "value": number, "text": value.to_string() })
}

/// What a shot drew.
#[derive(Default)]
pub struct ShotStats {
    /// What the view says at each of [`Look::probes`].
    pub probes: Vec<DebugProbe>,
    /// The density view's target and tolerance.
    pub density: (f32, f32),
    pub post_passes: u32,
    pub bloom_levels: u32,
    pub glows: u32,
    pub graded_models: u32,
    pub graded_env: bool,
    /// The bake was left as it was: nothing it reads had changed.
    pub bake_skipped: bool,
}

/// How long a scene's effects have played in a shot, seconds: a still picture
/// of the first instant would show none.
const EFFECTS_FOR: f32 = 2.0;

/// A picture: width, height, RGBA8 and what drew it.
pub type Shot = (u32, u32, Vec<u8>, ShotStats);

/// Extra in-memory model uploaded alongside (or without) the project's
/// manifest bake (`cargo xtask model shot` of an undeclared file).
pub struct ExtraModel {
    pub logical: String,
    pub tmdl: Vec<u8>,
}

/// `file` rendered headless as `family` shows it, with the post stack and
/// the debug view as `look` says and animated entities evaluated at `time` seconds. The console
/// families draw their bake's graded models and, for a scene the manifest
/// bakes with `bake_grading`, its graded environment. Seen from the scene's
/// camera on the entity `camera` (issue #339) when one is named, else from
/// the environment's.
pub fn shot(
    root: &Path,
    file: &Path,
    family: Family,
    look: &Look,
    size: Option<(u32, u32)>,
    camera: Option<&str>,
    time: f32,
) -> Result<Shot, String> {
    let platform = crate::ui_render::pipeline_platform(family);
    let m = manifest(root)?;
    let mut scene = trino_scene::Scene::load(file)?;
    let mut graded_env = false;
    // The consoles' bake grades a `bake_grading` scene's colors.
    if matches!(family, Family::N64 | Family::N3ds)
        && let Some((_, decl)) = m
            .scenes
            .iter()
            .find(|(_, d)| root.join(&d.file) == file || Path::new(&d.file) == file)
        && let Some(lut) =
            trino_asset_pipeline::model::scene_grading(&root.join("assets"), &m, decl, platform)?
    {
        let lut = Lut::parse(&lut).map_err(|e| format!("{e:?}"))?;
        scene.environment = scene.environment.graded(&lut);
        graded_env = true;
    }
    let mut frames = shot_scenes(
        root,
        &[scene],
        family,
        look,
        size,
        camera,
        time,
        &[],
        &file.display().to_string(),
    )?;
    let (w, h, rgba, mut stats) = frames.pop().unwrap();
    stats.graded_env = graded_env;
    Ok((w, h, rgba, stats))
}

/// The products of a scene a shot draws, from the meshes it baked.
fn shot_products(
    root: &Path,
    family: Family,
    resolved: &trino_scene::Resolved,
    lib: &trino_scene::Library,
    target: trino_scene::Target,
    label: &str,
) -> Result<trino_asset_pipeline::products::Products, String> {
    use trino_asset_pipeline::products::{self, DirMeshes, Request, Stages};
    let manifest = manifest(root)?;
    let baked = root
        .join("target/assets")
        .join(format!("post-{}", family.key()));
    let meshes = DirMeshes::read(&baked, root)?;
    let file = Path::new(label);
    let file = file.strip_prefix(root).unwrap_or(file).to_string_lossy();
    let req = Request {
        scene: products::scene_name(&manifest, &file),
        target,
        lib,
        manifest: &manifest,
        meshes: &meshes,
        stages: Stages::ALL,
        cancel: None,
    };
    let made = products::generate(resolved, &req);
    match made.problems.first() {
        Some(p) => Err(format!("{label}: {}", p.message)),
        None => Ok(made),
    }
}

/// The bake a shot draws from: skipped when nothing it reads or wrote
/// changed since this program's last (`bake_if_stale`, as the editor opens
/// a project), everything with `TRINO_BAKE=full`. True when it was skipped.
fn bake(root: &Path, platform: Platform, out: &Path) -> Result<bool, String> {
    use trino_asset_pipeline::{BakeMode, Baked};
    let assets = root.join("assets");
    let made = if BakeMode::from_env() == BakeMode::Full {
        trino_asset_pipeline::bake_and_stamp(&assets, platform, out).map(|_| false)
    } else {
        let threads = crate::threads::build();
        trino_asset_pipeline::bake_if_stale_on(&assets, platform, out, threads)
            .map(|b| matches!(b, Baked::UpToDate { .. }))
    };
    made.map_err(|e| e.to_string())
}

/// A baked sprite as a shot shows it: a color by its first level, as shots
/// always did; a data map (issue #365) with its chain, which a far wall reads.
pub fn upload_sprite(r: &mut PcRenderer, s: &trino_asset_pipeline::LoadedSprite) {
    let (id, w, h) = (trino_core::SpriteId(s.id), s.width, s.height);
    if s.mip_alpha.is_color() {
        r.upload_sprite(id, w, h, &s.rgba);
    } else {
        r.upload_sprite_mipmapped_with(id, w, h, &s.rgba, s.mip_alpha);
    }
}

/// What a bake's blobs give a renderer: its grading tables and its surface
/// palettes, as a game's host does it.
pub(crate) fn upload_blobs(
    r: &mut PcRenderer,
    blobs: &[trino_asset_pipeline::LoadedBlob],
) -> Result<(), String> {
    for b in blobs {
        r.take_lut_blob(b.id, &b.bytes);
    }
    let by_id = blobs.iter().map(|b| (b.id, b.bytes.as_slice())).collect();
    crate::ui_render::upload_palettes(r, &by_id)
}

/// Render one or more in-memory scenes through the exact `scene shot`
/// pipeline (`PcRenderer::new_headless`, manifest assets plus optional
/// `extras`, `resolve_for(..., time, target)`, lights, effects, 3-frame draw).
/// Shared by `scene shot` and `model shot` so a single-model shot matches
/// `scene shot` byte for byte.
#[allow(clippy::too_many_arguments)]
pub fn shot_scenes(
    root: &Path,
    scenes: &[trino_scene::Scene],
    family: Family,
    look: &Look,
    size: Option<(u32, u32)>,
    camera: Option<&str>,
    time: f32,
    extras: &[ExtraModel],
    label: &str,
) -> Result<Vec<Shot>, String> {
    let platform = crate::ui_render::pipeline_platform(family);
    let mut r = pollster::block_on(PcRenderer::new_headless(crate::ui_render::profile(family)))
        .map_err(|e| format!("no GPU renderer: {e}"))?;
    if matches!(family, Family::Pc | Family::Web) {
        let (w, h) = size.unwrap_or((1280, 720));
        r.set_internal_size(w, h);
    }
    r.set_post_view(look.post);
    if let Some((near, far)) = look.range {
        r.set_debug_view_range(near, far);
    }
    if root.join("assets/manifest.toml").is_file()
        && let Some(art) = manifest(root)?.art
        && let Some(target) = art.texel_density.as_ref().and_then(|t| t.get(platform))
    {
        r.set_project_density(target, art.tolerance());
    }
    if let Some((target, tolerance)) = look.density {
        r.set_debug_view_density(target, tolerance);
    }
    if !r.set_debug_view(look.view) {
        let has: Vec<_> = DebugView::active()
            .filter(|v| r.offers_view(*v))
            .map(DebugView::key)
            .collect();
        return Err(format!(
            "--view {}: the {} look has {}",
            look.view.key(),
            family.key(),
            has.join(", ")
        ));
    }
    let mut base_graded_models = 0u32;
    let mut bake_skipped = false;
    let (mut lib, defs) = if root.join("assets/manifest.toml").is_file() {
        let baked = root
            .join("target/assets")
            .join(format!("post-{}", family.key()));
        bake_skipped = bake(root, platform, &baked)?;
        let assets = trino_asset_pipeline::load_dir(&baked, None)?;
        let m = manifest(root)?;
        for s in assets.sprites {
            upload_sprite(&mut r, &s);
        }
        for model in assets.models {
            let graded = m
                .models
                .get(model.logical.trim_start_matches("models/"))
                .is_some_and(|d| d.grading.is_some());
            base_graded_models += (graded && matches!(family, Family::N64 | Family::N3ds)) as u32;
            r.upload_mesh(ModelId(model.id), model.tmdl);
        }
        upload_blobs(&mut r, &assets.blobs)?;
        let mut lib = trino_scene::Library::load(root);
        trino_asset_pipeline::manifest_model_facts(&root.join("assets")).fill(&mut lib);
        lib.impostors = trino_asset_pipeline::impostor::baked(&root.join("assets"));
        let defs = trino_asset_pipeline::particles::load_all(&root.join("assets"));
        (lib, defs)
    } else {
        (trino_scene::Library::default(), Default::default())
    };
    for extra in extras {
        let id = trino_core::asset_id(&extra.logical);
        if let Some(bounds) = trino_asset_pipeline::model::tmdl_bounds(&extra.tmdl) {
            lib.model_bounds.insert(extra.logical.clone(), bounds);
        }
        r.upload_mesh(ModelId(id), extra.tmdl.clone());
    }
    let target = match family {
        Family::N64 => trino_scene::Target::N64,
        Family::N3ds => trino_scene::Target::N3ds,
        Family::Pc => trino_scene::Target::Pc,
        Family::Web => trino_scene::Target::Web,
    };
    let mut out = Vec::with_capacity(scenes.len());
    for scene in scenes {
        let mut stats = ShotStats {
            graded_models: base_graded_models,
            bake_skipped,
            ..Default::default()
        };
        let mut resolved = trino_scene::resolve_for(scene, &lib, time, target);
        // The scene's products (issue #381), from the bake above.
        let mut masks = Vec::new();
        let mut foliage = Vec::new();
        if trino_asset_pipeline::products::wanted(&resolved) {
            let made = shot_products(root, family, &resolved, &lib, target, label)?;
            for m in &made.models {
                r.upload_mesh(m.id, m.tmdl.clone());
            }
            // (Painted instances, issue #372.)
            for b in made.blobs.iter().filter(|b| b.format == "TPNM") {
                r.upload_mask(b.id, &b.bytes);
            }
            masks = trino_asset_pipeline::products::apply_with_masks(&mut resolved, &made);
            foliage = made.blobs;
        }
        let env = &scene.environment;
        let through = match camera {
            None => None,
            Some(name) => {
                let named = resolved.camera(name);
                Some(named.map_err(|why| format!("--camera {name}: {why}"))?)
            }
        };
        let cam = through.map_or(env.core_camera(), |(item, c)| c.at(&item.matrix));
        let mut effects = trino_asset_pipeline::particles::EffectPlayback::default();
        for _ in 0..(EFFECTS_FOR * 30.0) as u32 {
            let seen = (cam.eye, 1.0);
            let said = effects.step(&defs, &resolved.items, target, seen, 1.0 / 30.0);
            if let Some(e) = said.into_iter().next() {
                return Err(e);
            }
        }
        let missing: Vec<LutId> = resolved
            .post
            .and_then(|p| p.grading)
            .filter(|l| matches!(family, Family::Pc | Family::Web) && !r.has_lut(*l))
            .into_iter()
            .collect();
        if let Some(l) = missing.first() {
            return Err(format!(
                "{label}: its grading LUT ({:#010x}) is not in the manifest",
                l.0
            ));
        }
        // The scene's lights this platform picks from the camera (issue #176).
        let mut lamps = trino_core::LightPicker::new();
        let (w, h) = r.internal_size();
        let screen = trino_core::Vec2::new(w as f32, h as f32);
        lamps.pick(
            &trino_core::LightView::new(&cam, screen),
            r.caps(),
            f32::INFINITY,
            resolved.light_sources(resolved.visible_cells(&cam, screen)),
        );
        for _ in 0..3 {
            let c = env.clear;
            r.begin_frame(Color::rgb(c[0], c[1], c[2]));
            r.set_camera(&cam);
            r.set_light(&env.core_light());
            r.set_ambient_occlusion(env.core_ao().as_ref());
            r.set_linear_light(env.core_linear_light().as_ref());
            r.set_linear_blend(env.core_linear_blend().as_ref());
            r.set_shadows(resolved.shadows.as_ref());
            r.set_shadow_receivers(&resolved.receivers());
            r.set_post(resolved.post.as_ref());
            r.set_wind(time, env.core_wind().as_ref());
            lamps.apply(&mut r);
            if resolved.items.iter().any(|i| i.liquid.is_some()) {
                r.set_water(time, &[]);
            }
            stats.glows = 0;
            for (index, item) in resolved.items.iter().enumerate() {
                // (A doorway's card hides a room that is not loaded; here all is.)
                if item.stand_in()
                    || through.is_some_and(|(from, c)| !item.shown_by(from, &c, &lib.model_bounds))
                {
                    continue;
                }
                // (The level, a material per part, maps, layers and its liquid, as
                // a scene draws them.)
                let scales = (r.lod_bias(), r.lod_view());
                let now = item.lod_step(None, cam.eye, scales, false);
                let access = trino_core::NodeAccess::NONE;
                r.set_draw_mask(masks.get(index).copied().flatten());
                item.draw_lod(&mut r, &now, &item.matrix, cam.eye, &item.params, &access);
                r.set_draw_mask(None);
                if let Some(g) = &item.glow {
                    let p = item.matrix.transform_point(trino_core::Vec3::ZERO);
                    stats.glows += trino_core::draw_glow(&mut r, g, p) as u32;
                }
            }
            // The scene's plants (issue #374), thinned as a game at the
            // renderer's preset thins them (High's without one).
            let preset = r.quality().unwrap_or(trino_core::QualitySettings::HIGH);
            let plants = trino_core::foliage::FoliageView::with_quality(cam.eye, &preset);
            let seen = resolved.plants_seen(resolved.visible_cells(&cam, screen));
            for blob in foliage.iter().filter(|b| b.format == "TFOL" && seen) {
                if let Ok(f) = trino_core::foliage::Foliage::parse(&blob.bytes) {
                    f.draw(&mut r, &plants);
                }
            }
            effects.draw(&mut r);
            r.end_frame();
        }
        let t = r.frame_times();
        stats.post_passes = t.post_passes;
        stats.bloom_levels = t.bloom_levels;
        stats.density = r.debug_view_spread(DebugView::Density);
        let (w, h) = r.internal_size();
        for &(x, y) in &look.probes {
            let outside = || format!("--probe {x},{y}: the picture is {w}x{h}");
            // (A frame without 3D has nothing under any pixel.)
            let value = r
                .read_view(x, y)
                .or((x < w && y < h).then_some(DebugProbe::Background));
            stats.probes.push(value.ok_or_else(outside)?);
        }
        out.push((w, h, r.read_offscreen(), stats));
    }
    Ok(out)
}
