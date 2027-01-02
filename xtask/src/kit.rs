//! `cargo xtask kit check|stress|list` (issue #370, ADR 0126): the checks of
//! a modular kit over its parts baked as each platform bakes them, the stress
//! scene and its sheet.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::json;
use trino_asset_pipeline::texel::{ArtDecl, DEFAULT_TOLERANCE, Textures};
use trino_asset_pipeline::{Manifest, Platform};
use trino_core::SpriteId;
use trino_core::{Family, ModelId};
use trino_scene::kit::check::{Art, Level, Report, check};
use trino_scene::kit::stress::{Stress, stress};
use trino_scene::kit::{self, Kit, geom};
use trino_scene::trim::load_layouts;
use trino_scene::{Library, Target};

pub const USAGE: &str = "usage: cargo xtask kit check <kit> [--platform pc|n64|3ds|web] [--json]
       cargo xtask kit stress <kit> [--out <sheet.png>] [--scene <file.scene.ron>] [--size WxH] [--json]
       cargo xtask kit list [--json]";

/// The size of one view of a sheet.
const TILE: (u32, u32) = (480, 360);
/// Pixels between two views.
const PAD: u32 = 4;

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    let done = match args {
        ["check", rest @ ..] => Args::parse(rest).and_then(|a| check_cmd(root, &a)),
        ["stress", rest @ ..] => Args::parse(rest).and_then(|a| stress_cmd(root, &a)),
        ["list", rest @ ..] => Args::parse(rest).and_then(|a| list(root, &a)),
        _ => Err(USAGE.to_string()),
    };
    match done {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("xtask: {e}");
            ExitCode::FAILURE
        }
    }
}

struct Args<'a> {
    json: bool,
    kit: Option<&'a str>,
    targets: Vec<Target>,
    out: Option<&'a str>,
    scene: Option<&'a str>,
    size: (u32, u32),
}

impl<'a> Args<'a> {
    fn parse(args: &[&'a str]) -> Result<Args<'a>, String> {
        let mut a = Args {
            json: false,
            kit: None,
            targets: Target::ALL.to_vec(),
            out: None,
            scene: None,
            size: TILE,
        };
        let mut it = args.iter();
        while let Some(&arg) = it.next() {
            let mut value = || {
                it.next()
                    .copied()
                    .ok_or_else(|| format!("{arg} needs a value\n{USAGE}"))
            };
            match arg {
                "--json" => a.json = true,
                "--out" => a.out = Some(value()?),
                "--scene" => a.scene = Some(value()?),
                "--platform" => {
                    let v = value()?;
                    let t = Target::parse(v).ok_or_else(|| format!("unknown platform `{v}`"))?;
                    a.targets = vec![t];
                }
                "--size" => {
                    let v = value()?;
                    a.size = v
                        .split_once('x')
                        .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
                        .filter(|&(w, h)| (16..=2048).contains(&w) && (16..=2048).contains(&h))
                        .ok_or_else(|| format!("--size is WxH, 16 to 2048, not `{v}`"))?;
                }
                other if a.kit.is_none() && !other.starts_with("--") => a.kit = Some(other),
                other => return Err(format!("unexpected `{other}`\n{USAGE}")),
            }
        }
        Ok(a)
    }

    fn kit(&self, root: &Path) -> Result<(String, Kit), String> {
        let arg = self.kit.ok_or_else(|| USAGE.to_string())?;
        find(root, arg)
    }
}

/// A kit by name (`old_town`, `kits/old_town`) or by its file.
fn find(root: &Path, arg: &str) -> Result<(String, Kit), String> {
    let file: PathBuf = if arg.ends_with(kit::KIT_EXT) {
        root.join(arg)
    } else {
        let name = arg.trim_start_matches("kits/");
        root.join(kit::KITS_DIR)
            .join(format!("{name}{}", kit::KIT_EXT))
    };
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.strip_suffix(kit::KIT_EXT))
        .ok_or_else(|| format!("`{arg}` names no kit"))?
        .to_string();
    Ok((name, Kit::load(&file)?))
}

/// The models a kit's parts draw, baked as each target bakes them.
pub struct Baked {
    meshes: Meshes,
    /// Those with a relief strip once more, without it: what `trims` reads.
    uncut: Meshes,
}

type Meshes = HashMap<Target, HashMap<u32, Vec<u8>>>;

impl Baked {
    pub fn get(&self, target: Target, id: ModelId) -> Option<&[u8]> {
        self.meshes.get(&target)?.get(&id.0).map(Vec::as_slice)
    }

    fn uncut(&self, target: Target, id: ModelId) -> Option<&[u8]> {
        self.uncut.get(&target)?.get(&id.0).map(Vec::as_slice)
    }
}

pub fn bake(root: &Path, lib: &Library, kit: &Kit, targets: &[Target]) -> Result<Baked, String> {
    let assets = root.join("assets");
    let manifest = trino_asset_pipeline::Manifest::load(&assets.join("manifest.toml"))
        .map_err(|e| e.to_string())?;
    let mut out = Meshes::new();
    let mut uncut = Meshes::new();
    for &target in targets {
        let platform = trino_asset_pipeline::Platform::of(target);
        let meshes: &mut HashMap<u32, Vec<u8>> = out.entry(target).or_default();
        for prefab in kit.prefabs() {
            for (id, path) in geom::models_of(lib, prefab, target) {
                if meshes.contains_key(&id.0) {
                    continue;
                }
                let name = path.strip_prefix("models/").unwrap_or(&path);
                // (A model the manifest does not have is said by the check,
                // with the part that draws it.)
                let Some(decl) = manifest.models.get(name).filter(|d| d.bakes_for(target)) else {
                    continue;
                };
                let said = |e: String| format!("model `{path}` ({}): {e}", target.key());
                let src = trino_asset_pipeline::resolve_source(&assets, platform, &decl.file)
                    .map_err(|e| said(e.to_string()))?;
                let mut options = decl.options_for(platform, name);
                let bake = |options: &_| {
                    trino_asset_pipeline::bake_model(&src, options).map_err(|e| said(e.to_string()))
                };
                meshes.insert(id.0, bake(&options)?);
                if options.relief.take().is_some() {
                    let flat = uncut.entry(target).or_default();
                    flat.insert(id.0, bake(&options)?);
                }
            }
        }
    }
    Ok(Baked { meshes: out, uncut })
}

/// `kit` of the project at `root` held to what `kit check` asks, on `targets`.
fn checked(root: &Path, kit: &Kit, targets: &[Target]) -> Result<Report, String> {
    let lib = crate::scene::load_library(root);
    let baked = bake(root, &lib, kit, targets)?;
    // What `texel_density` and `trims` are held by: the PC's pictures.
    let path = root.join("assets/manifest.toml");
    let manifest = Manifest::load(&path)?;
    let textures = Textures::load(&root.join("assets"), &manifest, Platform::Pc);
    let (layouts, layout_errors) = load_layouts(root);
    let assets = root.join("assets");
    let palette_error = kit
        .palette
        .as_deref()
        .and_then(|name| trino_asset_pipeline::palette::load_def(&assets, &manifest, name).err());
    let model_palette = |path: &str| {
        let name = path.strip_prefix("models/").unwrap_or(path);
        manifest.models.get(name)?.palette.clone()
    };
    let picture = |id: u32| {
        let (name, size) = textures.get(SpriteId(id))?;
        Some((name.to_string(), size))
    };
    let art = Art {
        picture: &picture,
        layouts: &layouts,
        layout_errors: &layout_errors,
        tolerance: manifest
            .art
            .as_ref()
            .map_or(DEFAULT_TOLERANCE, ArtDecl::tolerance),
        uncut: &|t, id| baked.uncut(t, id),
        model_palette: &model_palette,
        palette_error: palette_error.as_deref(),
    };
    Ok(check(kit, &lib, targets, &|t, id| baked.get(t, id), &art))
}

/// The errors `kit check` finds in the kit `name` of the project at `root`,
/// on every target (the arch smoke's aged pieces).
pub fn errors_of(root: &Path, name: &str) -> Result<Vec<String>, String> {
    let (_, kit) = find(root, name)?;
    let report = checked(root, &kit, &kit.targets(&Target::ALL))?;
    Ok(report.errors().map(|p| p.message.clone()).collect())
}

fn check_cmd(root: &Path, a: &Args) -> Result<bool, String> {
    let (name, kit) = a.kit(root)?;
    let targets = kit.targets(&a.targets);
    if targets.is_empty() {
        return Err(format!(
            "kit `{name}` is for {}",
            kit.platforms.join(" and ")
        ));
    }
    let report = checked(root, &kit, &targets)?;
    let errors = report.errors().count();
    let warnings = report.problems.len() - errors;
    if a.json {
        println!("{}", report_json(&name, &report));
    } else {
        for p in &report.problems {
            let level = match p.level {
                Level::Error => "error",
                Level::Warning => "warning",
            };
            println!("{level}: {}", p.message);
        }
        for v in &report.variants {
            let costs: Vec<String> = v
                .costs
                .iter()
                .map(|c| {
                    format!(
                        "{} {} tris, {} draws, {} textures",
                        c.target.key(),
                        c.tris,
                        c.draws,
                        c.textures
                    )
                })
                .collect();
            println!("{} ({}): {}", v.part, v.prefab, costs.join("; "));
        }
        println!(
            "kit `{name}`: {} variants, {errors} errors, {warnings} warnings",
            report.variants.len()
        );
    }
    Ok(errors == 0)
}

fn report_json(name: &str, report: &Report) -> String {
    let problems: Vec<_> = report
        .problems
        .iter()
        .map(|p| {
            let level = match p.level {
                Level::Error => "error",
                Level::Warning => "warning",
            };
            json!({ "level": level, "part": p.part, "message": p.message })
        })
        .collect();
    let variants: Vec<_> = report
        .variants
        .iter()
        .map(|v| {
            let costs: Vec<_> = v
                .costs
                .iter()
                .map(|c| {
                    json!({
                        "platform": c.target.key(),
                        "tris": c.tris,
                        "draws": c.draws,
                        "materials": c.materials,
                        "textures": c.textures,
                    })
                })
                .collect();
            json!({ "part": v.part, "prefab": v.prefab, "costs": costs })
        })
        .collect();
    json!({
        "kit": name,
        "errors": report.errors().count(),
        "warnings": report.problems.len() - report.errors().count(),
        "problems": problems,
        "variants": variants,
    })
    .to_string()
}

/// The stress scene of a kit, on the PC's geometry.
pub fn stress_scene(root: &Path, name: &str, kit: &Kit) -> Result<Stress, String> {
    let lib = crate::scene::load_library(root);
    let baked = bake(root, &lib, kit, &[Target::Pc])?;
    stress(name, kit, &lib, &|id| baked.get(Target::Pc, id))
}

fn stress_cmd(root: &Path, a: &Args) -> Result<bool, String> {
    let (name, kit) = a.kit(root)?;
    let made = stress_scene(root, &name, &kit)?;
    let scene = a.scene.map_or_else(
        || {
            root.join("target/kits")
                .join(format!("{name}.stress.scene.ron"))
        },
        |s| root.join(s),
    );
    if let Some(dir) = scene.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    made.scene.save(&scene)?;
    let mut sheet = None;
    if let Some(out) = a.out {
        let (w, h, rgba) = sheet_of(root, &made, a.size)?;
        let out = root.join(out);
        crate::ui_render::write_png(&out, w, h, &rgba)?;
        sheet = Some(out);
    }
    if a.json {
        println!(
            "{}",
            json!({
                "kit": name,
                "scene": scene.display().to_string(),
                "sheet": sheet.as_ref().map(|s| s.display().to_string()),
                "views": made.views,
                "notes": made.notes,
            })
        );
    } else {
        for note in &made.notes {
            println!("note: {note}");
        }
        println!("scene: {}", scene.display());
        if let Some(s) = sheet {
            println!("sheet: {} ({} views)", s.display(), made.views.len());
        }
    }
    Ok(true)
}

/// One picture per assembly, three to a row, rendered as `scene shot` does.
pub fn sheet_of(
    root: &Path,
    made: &Stress,
    size: (u32, u32),
) -> Result<(u32, u32, Vec<u8>), String> {
    // One renderer and one bake for all: the same scene once per view, its
    // camera under one name.
    let scenes: Vec<trino_scene::Scene> = made
        .views
        .iter()
        .map(|view| {
            let mut scene = made.scene.clone();
            for e in scene.entities.iter_mut().filter(|e| &e.name == view) {
                e.name = "sheet".into();
            }
            scene
        })
        .collect();
    let shots = crate::post::shot_scenes(
        root,
        &scenes,
        Family::Pc,
        &crate::post::Look::default(),
        Some(size),
        Some("sheet"),
        0.0,
        &[],
        "kit stress",
    )?;
    let (w, h) = shots.first().map(|s| (s.0, s.1)).ok_or("nothing to show")?;
    let columns = (shots.len() as u32).min(3);
    let rows = (shots.len() as u32).div_ceil(columns);
    let (width, height) = (
        columns * w + (columns - 1) * PAD,
        rows * h + (rows - 1) * PAD,
    );
    let mut sheet = [24u8, 24, 28, 255].repeat((width * height) as usize);
    for (i, (_, _, rgba, _)) in shots.iter().enumerate() {
        let (cx, cy) = (i as u32 % columns, i as u32 / columns);
        let (x, y) = (cx * (w + PAD), cy * (h + PAD));
        for line in 0..h {
            let from = (line * w * 4) as usize;
            let to = (((y + line) * width + x) * 4) as usize;
            sheet[to..to + (w * 4) as usize].copy_from_slice(&rgba[from..from + (w * 4) as usize]);
        }
    }
    Ok((width, height, sheet))
}

fn list(root: &Path, a: &Args) -> Result<bool, String> {
    let (kits, errors) = kit::load_all(root);
    for e in &errors {
        eprintln!("xtask: {e}");
    }
    if a.json {
        let items: Vec<_> = kits
            .iter()
            .map(|(name, k)| {
                json!({
                    "name": name,
                    "footprint": k.footprint,
                    "parts": k.parts.len(),
                    "variants": k.parts.iter().map(|p| p.prefabs.len()).sum::<usize>(),
                    "runs": k.runs.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
                })
            })
            .collect();
        println!("{}", json!({ "kits": items, "errors": errors }));
    } else {
        for (name, k) in &kits {
            let variants: usize = k.parts.iter().map(|p| p.prefabs.len()).sum();
            println!(
                "{name}: {} parts, {variants} variants, {} runs",
                k.parts.len(),
                k.runs.len()
            );
        }
        if kits.is_empty() && errors.is_empty() {
            println!("no kits under {}/", kit::KITS_DIR);
        }
    }
    Ok(errors.is_empty())
}
