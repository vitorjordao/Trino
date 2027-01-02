//! `cargo xtask scene <check|export>` — text-first tooling for scenes,
//! prefabs and materials (the loop an AI agent or a script uses after
//! editing the RON files by hand).
//!
//! - `scene check [scene.ron ...]` parses every material/prefab and the
//!   given scenes (default: all of `scenes/`), resolves them and prints
//!   warnings (missing references, prefab cycles, stale overrides).
//!   Non-zero exit on parse errors or warnings.
//!   It also resolves every scene for each platform and flags a variant
//!   (or base model) the manifest does not bake for that platform, an
//!   `Asset` prop naming no asset the manifest declares, and a `props` kind
//!   whose key has another type in another scene (issue #174). With
//!   `assets/props.schema.ron` every `props`, in scenes and prefabs, hidden
//!   entities included, is held to it (issue #175), and what an instance
//!   gives a part too, and with `assets/tags.ron` every tag to that list
//!   (issue #335). An override whose target names several parts, and a
//!   transform whose `rot` and `quat` are two rotations (issue #327), are
//!   warnings, and the exit code stays 0. So is a camera inside a solid
//!   collider or under a surface it then does not see (issue #381).
//!   `--json` prints the scenes, errors and warnings as JSON.
//! - `scene export [--platform pc|n64|3ds] <scene.ron> <out.rs>` writes the
//!   scene as `no_std` Rust data (`trino_core::SceneNode`) for console
//!   games, with that platform's variants applied (default `pc`; a hardware
//!   tier, `n64_expanded` / `n3ds_new`, applies its own over its console's).
//!   Other warnings are printed and the file is written; a `props` error on
//!   that platform (a broken reference, a wrong type, ...) fails it with the
//!   message `scene check` prints, as the bake does, and so does a prefab, a
//!   material or a props schema that doesn't load.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use trino_asset_pipeline::products::{self, MapMeshes, Products, Request, Stages};
use trino_asset_pipeline::scene_check::{self, Checker};
use trino_asset_pipeline::texel::{self, Periods, ProjectArt, Textures};
use trino_scene::{Library, Resolved, Scene, Target, codegen, resolve_for};

const USAGE: &str = "xtask: usage:\n  cargo xtask scene check [scene.ron ...] [--json]\n  \
                     cargo xtask scene export [--platform pc|n64|3ds|web|n64_expanded|n3ds_new] \
                     [--bake-grading] <scene.ron> <out.rs>\n  \
                     cargo xtask scene shot <scene.ron> [--platform pc|n64|3ds|web] \
                     [--post game|on|off|bloom] [--view <view> [--range <near,far>] \
                     [--density <px/m>[,<tolerance>]] [--probe <x,y>]..] [--camera <entity>] \
                     [--time <seconds>] [--size WxH] [--out <file.png>] [--json]\n  \
                     cargo xtask scene budget <scene.ron> \
                     [--platform pc|n64|3ds|web|n64_expanded|n3ds_new] \
                     [--camera <entity>|x,y,z:x,y,z] [--stereo] [--json] [--no-products]\n  \
                     cargo xtask scene path <scene.ron> <entity> [--key k] [--step m] \
                     [--within entity] [--platform pc|n64|3ds|web] [--smooth] [--closed] [--json]";

/// `--platform`'s values, for its error.
const PLATFORMS: &str = "pc, n64, 3ds, web, n64_expanded or n3ds_new";

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    match args {
        ["check", files @ ..] => check(root, files),
        ["budget", rest @ ..] => budget(root, rest),
        ["shot", rest @ ..] => crate::post::scene_shot_cmd(root, rest),
        ["path", rest @ ..] => crate::scene_path::run(root, rest),
        ["export", rest @ ..] => {
            let mut target = Target::Pc;
            let mut files = Vec::new();
            let mut grade = false;
            let mut it = rest.iter();
            while let Some(a) = it.next() {
                if *a == "--bake-grading" {
                    grade = true;
                } else if *a == "--platform" {
                    match it.next().and_then(|v| Target::parse(v)) {
                        Some(t) => target = t,
                        None => {
                            eprintln!("xtask: --platform needs {PLATFORMS}\n{USAGE}");
                            return ExitCode::FAILURE;
                        }
                    }
                } else {
                    files.push(*a);
                }
            }
            match files.as_slice() {
                [input, output] => export(root, Path::new(input), Path::new(output), target, grade),
                _ => {
                    eprintln!("{USAGE}");
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

/// Materials + prefabs from disk, plus baked model bounds (`Auto`
/// colliders resolve against them) and the PC's levels of detail.
pub fn load_library(root: &Path) -> Library {
    library_for(root, trino_asset_pipeline::Platform::Pc)
}

/// [`load_library`] with the levels `platform` makes of its own masters.
fn library_for(root: &Path, platform: trino_asset_pipeline::Platform) -> Library {
    let mut lib = Library::load(root);
    trino_asset_pipeline::platform_model_facts(&root.join("assets"), platform).fill(&mut lib);
    lib.impostors = trino_asset_pipeline::impostor::baked(&root.join("assets"));
    lib
}

/// A `props` problem as `scene check` prints it: `[n64]` before what only a
/// console's variants break (the PC's are bare).
fn platform_message(path: &Path, target: Target, w: &str) -> String {
    if target == Target::Pc {
        format!("{}: {w}", path.display())
    } else {
        format!("{}: [{}] {w}", path.display(), target.key())
    }
}

/// A file under the project as `--json` names it: with `/` on every system.
fn under(root: &Path, file: &Path) -> String {
    let path = file
        .strip_prefix(root)
        .unwrap_or(file)
        .display()
        .to_string();
    path.replace(std::path::MAIN_SEPARATOR, "/")
}

/// `scene check --json`'s problem: the file, the entity's index path and name
/// when it is one entity's, and what the plain command prints after them.
fn problem_json(root: &Path, p: &scene_check::Problem) -> serde_json::Value {
    serde_json::json!({
        "file": p.file.as_ref().map(|f| under(root, f)),
        "entity": p.entity,
        "name": p.name,
        "message": p.message,
        "levels": p.levels.iter().map(|f| under(root, f)).collect::<Vec<_>>(),
    })
}

fn check(root: &Path, args: &[&str]) -> ExitCode {
    let json = args.contains(&"--json");
    let files: Vec<&str> = args.iter().copied().filter(|a| *a != "--json").collect();
    let lib = load_library(root);
    let scenes: Vec<PathBuf> = if files.is_empty() {
        scene_check::scene_files(root)
    } else {
        files.iter().map(|f| root.join(f)).collect()
    };
    let mut check = Checker::new(root, &lib);
    for path in &scenes {
        check.scene_file(path);
    }
    let report = check.report;
    let texel = texel_warnings(root, &lib, &report);
    let code = match report.errors().next() {
        Some(_) => ExitCode::FAILURE,
        None => ExitCode::SUCCESS,
    };
    if json {
        let scenes: Vec<_> = report
            .scenes
            .iter()
            .map(|(path, items)| serde_json::json!({ "path": under(root, path), "items": items }))
            .collect();
        let mut warnings: Vec<_> = report.warnings().map(|p| problem_json(root, p)).collect();
        warnings.extend(texel.iter().map(|m| serde_json::json!({ "message": m })));
        let errors: Vec<_> = report.errors().map(|p| problem_json(root, p)).collect();
        let out = serde_json::json!({
            "scenes": scenes,
            "materials": lib.materials.len(),
            "prefabs": lib.prefabs.len(),
            "files": report.files.len(),
            "errors": errors,
            "warnings": warnings,
        });
        println!("{out:#}");
        return code;
    }
    for (path, items) in &report.scenes {
        println!("ok  {} ({items} draw items)", path.display());
    }
    println!(
        "{} material(s), {} prefab(s), {} scene file(s)",
        lib.materials.len(),
        lib.prefabs.len(),
        report.files.len()
    );
    for p in report.warnings() {
        eprintln!("warning: {p}");
    }
    for p in texel {
        eprintln!("warning: {p}");
    }
    for p in report.errors() {
        eprintln!("error: {p}");
    }
    code
}

/// How many models off their texel density target `scene check` lists per
/// scene and platform, a line each (`scene budget --json` lists every
/// surface).
const TEXEL_LISTED: usize = 10;

/// The surfaces of the checked scenes outside `[art] texel_density` (issue
/// #363), each platform's worst first by its area on screen; nothing without
/// that key.
fn texel_warnings(root: &Path, lib: &Library, report: &scene_check::Report) -> Vec<String> {
    let assets = root.join("assets");
    let Ok(manifest) = trino_asset_pipeline::Manifest::load(&assets.join("manifest.toml")) else {
        return Vec::new();
    };
    if !manifest.judges_texel_density() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let project = manifest.art.as_ref().and_then(|a| a.texel_density.as_ref());
    let periods = std::cell::RefCell::new(Periods::default());
    for platform in trino_asset_pipeline::ship::built_platforms(root) {
        if project.and_then(|t| t.get(platform)).is_none() {
            continue;
        }
        let art = ProjectArt::load(&assets, &manifest, platform.into());
        for (path, _) in &report.scenes {
            let Ok(scene) = Scene::load(&root.join(path)) else {
                continue;
            };
            let surfaces = art.scene(&scene, lib, &manifest);
            let lines = surfaces.model_lines(TEXEL_LISTED, &|t| {
                periods.borrow_mut().get(&assets, &manifest, t, platform)
            });
            let off = surfaces.off_target_by_model().len();
            let at = format!("{}: [{}] texel density:", path.display(), platform.key());
            out.extend(lines.iter().map(|l| format!("{at} {l}")));
            if off > TEXEL_LISTED {
                out.push(format!(
                    "{at} ... and {} more models (scene budget lists all)",
                    off - TEXEL_LISTED
                ));
            }
        }
    }
    out
}

fn export(root: &Path, input: &Path, output: &Path, target: Target, grade: bool) -> ExitCode {
    let scene = match Scene::load(&root.join(input)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("xtask: {e}");
            return ExitCode::FAILURE;
        }
    };
    let lib = load_library(root);
    // A file of the library that doesn't load fails the export as it fails
    // `scene check` and the bake: without the schema, any props would do.
    if !lib.errors.is_empty() {
        for e in &lib.errors {
            eprintln!("error: {e}");
        }
        eprintln!("xtask: not written: {} library error(s)", lib.errors.len());
        return ExitCode::FAILURE;
    }
    // `--bake-grading` (issue #64): a console's export grades the scene's
    // colors through its `post.grading`, as its TSCN bake does.
    let lut = match grade.then(|| export_grading(root, &scene, target)) {
        Some(Err(e)) => {
            eprintln!("xtask: {e}");
            return ExitCode::FAILURE;
        }
        Some(Ok(l)) => l,
        None => None,
    };
    let parsed = match lut.as_deref().map(trino_core::Lut::parse) {
        Some(Err(e)) => {
            eprintln!("xtask: grading LUT: {e:?}");
            return ExitCode::FAILURE;
        }
        Some(Ok(l)) => Some(l),
        None => None,
    };
    // A props error on this platform fails the export as it fails `scene
    // check` and the bake (issue #174): the file would carry a reference
    // left unset, or a value of the wrong type, with exit code 0.
    let errors = resolve_for(&scene, &lib, 0.0, target).props_errors;
    if !errors.is_empty() {
        for e in &errors {
            eprintln!("error: {}", platform_message(&root.join(input), target, e));
        }
        eprintln!(
            "xtask: not written: {} props error(s) on {}",
            errors.len(),
            target.key()
        );
        return ExitCode::FAILURE;
    }
    let (code, warnings) = match export_code(root, input, &scene, &lib, target, parsed.as_ref()) {
        Ok(made) => made,
        Err(e) => {
            eprintln!("xtask: {e}");
            return ExitCode::FAILURE;
        }
    };
    for w in &warnings {
        eprintln!("warning: {w}");
    }
    match std::fs::write(root.join(output), code) {
        Ok(()) => {
            println!("wrote {} ({})", output.display(), target.key());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("xtask: cannot write {}: {e}", output.display());
            ExitCode::FAILURE
        }
    }
}

/// The module of `scene`, with its products (issue #381) in it.
fn export_code(
    root: &Path,
    input: &Path,
    scene: &Scene,
    lib: &Library,
    target: Target,
    lut: Option<&trino_core::Lut<'_>>,
) -> Result<(String, Vec<String>), String> {
    if !products::wanted(&resolve_for(scene, lib, 0.0, target)) {
        return Ok(codegen::to_rust_graded(scene, lib, target, lut));
    }
    let mut scene = scene.clone();
    if let Some(lut) = lut {
        scene.environment = scene.environment.graded(lut);
    }
    let assets = root.join("assets");
    let manifest = trino_asset_pipeline::Manifest::load(&assets.join("manifest.toml"))?;
    let input = input.strip_prefix("./").unwrap_or(input);
    let declared = manifest
        .scenes
        .values()
        .any(|d| Path::new(&d.file) == input);
    if !declared {
        return Err(format!(
            "{}: it generates meshes, which only the bake of a [scenes.*] entry writes: declare it in \
             assets/manifest.toml (`blob = false` for a game that ships the exported code)",
            input.display()
        ));
    }
    let mut resolved = resolve_for(&scene, lib, 0.0, target);
    let models = platform_models(&assets, &manifest, target);
    let file = input.to_string_lossy();
    let made = scene_products(root, &manifest, &file, lib, &resolved, target, &models);
    if let Some(p) = made.problems.first() {
        return Err(format!("{}: {}", input.display(), p.message));
    }
    products::apply(&mut resolved, &made);
    let painted = (made.edits.iter())
        .filter(|(_, e)| matches!(e, products::Edit::Mask { .. }))
        .count();
    let (mut code, mut warnings) = codegen::to_rust_of(&scene, lib, &resolved, target);
    if painted > 0 {
        warnings.push(format!(
            "{painted} painted instance(s) draw unpainted from exported code on {}: only a \
             baked scene ([scenes.*], TSCN) carries the masks there (ADR 0128)",
            target.key()
        ));
    }
    // (The PC's and the Web's plants are blobs: the code names them, and the
    // scene's bake holds them. A console's are patches among the nodes.)
    let plants: Vec<&str> = (made.blobs.iter())
        .filter(|b| b.format == "TFOL")
        .map(|b| b.name.as_str())
        .collect();
    // (A lawn painted bare, or a console, lists none: the constant a game
    // names stays.)
    let lawns = resolve_for(&scene, lib, 0.0, Target::Pc)
        .items
        .iter()
        .any(|i| i.art.as_ref().is_some_and(|a| a.foliage.is_some()));
    if lawns {
        code.push_str(&codegen::plants_rust(&plants, resolved.exterior_cell()));
    }
    Ok((code, warnings))
}

/// `target`'s own models (console overrides included; a tier has its
/// console's and its own), by logical path.
fn platform_models(
    assets: &Path,
    manifest: &trino_asset_pipeline::Manifest,
    target: Target,
) -> BTreeMap<String, Vec<u8>> {
    let platform = trino_asset_pipeline::Platform::of(target);
    // One read of each surface palette, however many models name it.
    let palettes = trino_asset_pipeline::palette::PaletteMemo::default();
    manifest
        .models
        .iter()
        .filter(|(_, d)| d.bakes_for(target))
        .filter_map(|(name, d)| {
            let src = trino_asset_pipeline::resolve_source(assets, platform, &d.file).ok()?;
            let opts = manifest
                .model_options(assets, platform, name, d, &palettes)
                .ok()?;
            let blob = trino_asset_pipeline::bake_model(&src, &opts).ok()?;
            Some((format!("models/{name}"), blob))
        })
        .collect()
}

/// The products of the resolved scene `file` for `target`, from `models`.
fn scene_products(
    root: &Path,
    manifest: &trino_asset_pipeline::Manifest,
    file: &str,
    lib: &Library,
    resolved: &Resolved,
    target: Target,
    models: &BTreeMap<String, Vec<u8>>,
) -> Products {
    let meshes = MapMeshes {
        models,
        project: root,
    };
    let req = Request {
        scene: products::scene_name(manifest, file),
        target,
        lib,
        manifest,
        meshes: &meshes,
        stages: Stages::ALL,
        cancel: None,
    };
    products::generate(resolved, &req)
}

/// The LUT a console export grades `scene` through (`None` on the PC and
/// the Web, which grade at run time).
fn export_grading(root: &Path, scene: &Scene, target: Target) -> Result<Option<Vec<u8>>, String> {
    let platform = match target {
        Target::N64 | Target::N64Expanded => trino_asset_pipeline::Platform::N64,
        Target::N3ds | Target::N3dsNew => trino_asset_pipeline::Platform::N3ds,
        Target::Pc | Target::Web => return Ok(None),
    };
    let grading = scene
        .environment
        .post
        .as_ref()
        .and_then(|p| p.grading.clone())
        .ok_or("--bake-grading needs `environment.post.grading` in the scene")?;
    let manifest = trino_asset_pipeline::Manifest::load(&root.join("assets/manifest.toml"))?;
    manifest
        .lut_blob(&root.join("assets"), platform, &grading)
        .map(Some)
}

/// Where `scene budget` looks from instead of the environment's camera.
enum Viewpoint {
    /// A camera entity of the scene, by its name path or the end of it.
    Entity(String),
    /// An eye and a target, with the environment camera's field of view.
    Look(trino_core::Vec3, trino_core::Vec3),
}

impl Viewpoint {
    fn parse(spec: &str) -> Result<Viewpoint, String> {
        let Some((eye, target)) = spec.split_once(':') else {
            return Ok(Viewpoint::Entity(spec.to_string()));
        };
        let point = |s: &str| {
            let [x, y, z] = crate::model::parse_vec3(s, "--camera")?;
            Ok::<_, String>(trino_core::Vec3::new(x, y, z))
        };
        let (eye, target) = (point(eye)?, point(target)?);
        if eye == target {
            return Err(format!("--camera {spec}: the eye is on the target"));
        }
        Ok(Viewpoint::Look(eye, target))
    }
}

/// `scene budget <scene.ron> [--platform p] [--camera c] [--json]`: what the
/// scene costs each platform from its camera (`trino_scene::budget`, the
/// editor's Game-view HUD), or from `--camera`: draws, T&L work, the N64's
/// RSP/CPU split and why, the
/// impostors, the LOD picks and the draws sent for nothing. `--platform
/// n64_expanded|n3ds_new` estimates a console's expanded tier (its variants,
/// its RAM and cores; issue #54).
fn budget(root: &Path, args: &[&str]) -> ExitCode {
    let mut targets = Target::ALL.to_vec();
    let mut json = false;
    let mut stereo = false;
    let mut no_products = false;
    let mut file = None;
    let mut from = None;
    let mut spec = "";
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match *a {
            "--json" => json = true,
            "--stereo" => stereo = true,
            "--camera" => match it.next().map(|v| (v, Viewpoint::parse(v))) {
                Some((v, Ok(f))) => (spec, from) = (v, Some(f)),
                Some((_, Err(e))) => {
                    eprintln!("xtask: {e}");
                    return ExitCode::FAILURE;
                }
                None => {
                    eprintln!("xtask: --camera needs an entity or x,y,z:x,y,z\n{USAGE}");
                    return ExitCode::FAILURE;
                }
            },
            "--no-products" => no_products = true,
            "--platform" => match it.next().and_then(|v| Target::parse(v)) {
                Some(t) => targets = vec![t],
                None => {
                    eprintln!("xtask: --platform needs {PLATFORMS}\n{USAGE}");
                    return ExitCode::FAILURE;
                }
            },
            other if file.is_none() && !other.starts_with("--") => file = Some(other),
            other => {
                eprintln!("xtask: unexpected `{other}`\n{USAGE}");
                return ExitCode::FAILURE;
            }
        }
    }
    let Some(file) = file else {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    };
    let scene = match Scene::load(&root.join(file)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("xtask: {e}");
            return ExitCode::FAILURE;
        }
    };
    let pc = load_library(root);
    let assets = root.join("assets");
    let manifest = match trino_asset_pipeline::Manifest::load(&assets.join("manifest.toml")) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("xtask: {e}");
            return ExitCode::FAILURE;
        }
    };
    let light = scene.environment.core_light();
    let tmem = n64_tmem(&assets, &manifest);
    let tmem = |id: trino_core::SpriteId| tmem.get(&id.0).copied().flatten();
    let mut rows = Vec::new();
    // The same with the scene's products (issue #381), and what made them.
    let mut after = Vec::new();
    let mut reports = Vec::new();
    // Texel density (issue #363), per target; `None` without a goal.
    let mut texel = Vec::new();
    let periods = std::cell::RefCell::new(Periods::default());
    for target in targets {
        // Each platform's own models, and its levels of them.
        let models = platform_models(&assets, &manifest, target);
        let platform = trino_asset_pipeline::Platform::of(target);
        let levels = manifest.models.values().any(|d| d.lods.is_some());
        let own = (levels && platform != trino_asset_pipeline::Platform::Pc)
            .then(|| library_for(root, platform));
        let lib = own.as_ref().unwrap_or(&pc);
        let mut meshes: std::collections::HashMap<u32, Vec<u8>> = models
            .iter()
            .map(|(name, blob)| (trino_core::asset_id(name), blob.clone()))
            .collect();
        let mut resolved = resolve_for(&scene, lib, 0.0, target);
        let mut camera = scene.environment.core_camera();
        // A camera entity with a `far` draws nothing past it.
        let mut through = None;
        match &from {
            None => {}
            Some(Viewpoint::Look(eye, at)) => (camera.eye, camera.target) = (*eye, *at),
            Some(Viewpoint::Entity(name)) => match resolved.camera(name) {
                Ok((item, view)) => {
                    camera = view.at(&item.matrix);
                    through = (view.far > 0.0).then(|| (item.clone(), view));
                }
                Err(why) => {
                    eprintln!("xtask: --camera {name} ({}): {why}", target.key());
                    return ExitCode::FAILURE;
                }
            },
        }
        let screen = trino_scene::budget::screen_of(target, trino_core::Vec2::new(640.0, 480.0));
        let row = |resolved: &Resolved,
                   masks: trino_scene::budget::Painted<'_>,
                   meshes: &std::collections::HashMap<u32, Vec<u8>>| {
            // (Without its model, not removed: the masks are by item.)
            let mut resolved = std::borrow::Cow::Borrowed(resolved);
            if let Some((item, view)) = &through {
                for i in resolved.to_mut().items.iter_mut() {
                    if !i.shown_by(item, view, &lib.model_bounds) {
                        i.model = None;
                    }
                }
            }
            let mut b = trino_scene::budget::estimate_painted(
                &resolved,
                masks,
                &|id| meshes.get(&id.0).map(Vec::as_slice),
                &camera,
                &light,
                screen,
                target,
            );
            // `--stereo` asks for the stereo frame even where the scene sets
            // none (the default separation and convergence).
            if stereo && b.stereo.is_none() {
                let def = trino_scene::StereoDef::default().core();
                b.stereo = trino_scene::budget::stereo_of(&b, Some(&def));
            }
            b
        };
        rows.push(row(&resolved, trino_scene::budget::Painted::NONE, &meshes));
        let goal = manifest.art.as_ref().and_then(|a| a.texel_density.as_ref());
        let density = goal.and_then(|t| t.get(platform)).map(|_| {
            let textures = Textures::load(&assets, &manifest, platform);
            texel::scene_surfaces(&scene, lib, &manifest, target, &textures, &|id| {
                meshes.get(&id.0).map(Vec::as_slice)
            })
        });
        texel.push((target, density));
        if !no_products && products::wanted(&resolved) {
            let made = scene_products(root, &manifest, file, lib, &resolved, target, &models);
            if let Some(p) = made.problems.first() {
                eprintln!("error: {}", p.message);
                return ExitCode::FAILURE;
            }
            let masks = products::apply_with_masks(&mut resolved, &made);
            let generated = made.models.into_iter().map(|m| (m.id.0, m.tmdl));
            meshes.extend(generated);
            let blob = |id: u32| {
                let mask = made.blobs.iter().find(|b| b.format == "TPNM" && b.id == id);
                mask.map(|b| b.bytes.as_slice())
            };
            let painted = trino_scene::budget::Painted {
                ids: &masks,
                blob: &blob,
            };
            after.push(row(&resolved, painted, &meshes));
            reports.push((target, made.report));
        }
    }
    if json {
        let q = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
        // Only with `--camera`: without it the rows are as they always were.
        let camera_key = match &from {
            None => String::new(),
            Some(_) => format!("\"camera\":{},", q(spec)),
        };
        let json_of = |rows: &[trino_scene::budget::FrameBudget]| -> String {
            let items: Vec<String> = rows
            .iter()
            .map(|b| {
                let reasons: Vec<String> = b
                    .off_rsp
                    .iter()
                    .map(|(r, n)| format!("{{\"reason\":{},\"draws\":{n}}}", q(r.label())))
                    .collect();
                let gpu_reasons: Vec<String> = b
                    .off_gpu
                    .iter()
                    .map(|(r, n)| format!("{{\"reason\":{},\"draws\":{n}}}", q(r.label())))
                    .collect();
                let pc_reasons: Vec<String> = b
                    .off_pc_gpu
                    .iter()
                    .map(|(r, n)| format!("{{\"reason\":{},\"draws\":{n}}}", q(r.label())))
                    .collect();
                let wasted: Vec<String> = b.wasted.iter().map(|w| q(w)).collect();
                let paths: Vec<String> = b
                    .paths
                    .iter()
                    .map(|p| {
                        let reason = match p.path {
                            trino_scene::budget::RenderPath::Cpu(r) => q(r),
                            _ => "null".into(),
                        };
                        format!(
                            "{{\"name\":{},\"path\":\"{}\",\"reason\":{reason}}}",
                            q(&p.name),
                            p.path.key(b.target)
                        )
                    })
                    .collect();
                let water: Vec<String> = b
                    .water
                    .iter()
                    .map(|w| {
                        let bytes: Option<u32> = [w.texture, w.detail]
                            .into_iter()
                            .flatten()
                            .map(tmem)
                            .sum();
                        format!(
                            "{{\"name\":{},\"tris\":{},\"cycles\":{},\"tmem_bytes\":{}}}",
                            q(&w.name),
                            w.tris,
                            w.cycles,
                            bytes.map_or("null".into(), |v| v.to_string())
                        )
                    })
                    .collect();
                let caps = trino_scene::budget::caps_of(b.target);
                let ram = if caps.ram_bytes == u32::MAX {
                    "null".to_string()
                } else {
                    caps.ram_bytes.to_string()
                };
                let stereo = match b.stereo {
                    Some(s) => format!(
                        "{{\"eyes\":{},\"tris\":{},\"gpu_vertex_passes\":{},\"cpu_draws\":{},\"cpu_verts\":{},\"separation\":{},\"convergence\":{}}}",
                        s.eyes,
                        s.tris,
                        s.gpu_vertex_passes,
                        s.cpu_draws,
                        s.cpu_verts,
                        s.separation,
                        s.convergence
                    ),
                    None => "null".into(),
                };
                // High-contrast outlines (issue #96): the draws they add.
                let o = &b.outlines;
                let outlines = format!(
                    "{{\"draws\":{},\"rsp\":{},\"tris\":{}}}",
                    o.draws, o.rsp, o.tris
                );
                let l = &b.lights;
                let names = |v: &[String]| {
                    v.iter().map(|n| q(n)).collect::<Vec<_>>().join(",")
                };
                let lights = format!(
                    "{{\"authored\":{},\"cap\":{},\"lit\":[{}],\"dark\":[{}],\"shadowed\":{},\"unshadowed\":{},\"draws\":{}}}",
                    l.authored,
                    l.cap,
                    names(&l.lit),
                    names(&l.dark),
                    l.shadowed,
                    l.unshadowed,
                    l.draws
                );
                let s = &b.shadows;
                let shadows = format!(
                    "{{\"tier\":\"{}\",\"casters\":{},\"blobs\":{},\"planar\":{},\"mapped\":{},\"over_budget\":{},\"undrawn\":{},\"receivers\":{}}}",
                    s.tier.key(),
                    s.casters,
                    s.blobs,
                    s.planar,
                    s.mapped,
                    s.over_budget,
                    s.undrawn,
                    s.receivers
                );
                let texel = texel
                    .iter()
                    .find(|(t, _)| *t == b.target)
                    .and_then(|(_, t)| t.as_ref())
                    .map_or(String::new(), |t| format!(",\"texel_density\":{}", texel_json(t)));
                format!(
                    "{{{camera_key}\"platform\":\"{}\",\"tier\":\"{}\",\"ram_bytes\":{ram},\"model_bytes\":{},\"cpu_cores\":{},\"cpu_mhz\":{},\"crowd_scale\":{},\"particle_scale\":{},\"draws\":{},\"tris\":{},\"verts\":{},\"culled\":{},\"billboards\":{},\"lod\":{:?},\"lod_tris\":{:?},\"rsp_draws\":{},\"rsp_tris\":{},\"cpu_draws\":{},\"off_rsp\":[{}],\"gpu_draws\":{},\"gpu_tris\":{},\"off_gpu\":[{}],\"pc_gpu_draws\":{},\"pc_gpu_tris\":{},\"off_pc_gpu\":[{}],\"wasted\":[{}],\"water\":[{}],\"paths\":[{}],\"web_calls\":{},\"web_pipelines\":{},\"web_switches\":{},\"web_warnings\":[{}],\"outlines\":{outlines},\"lights\":{lights},\"shadows\":{shadows},\"stereo\":{stereo},\"n64_cpu_us\":{},\"n64_rsp_us\":{},\"n64_frame_us\":{}{texel}}}",
                    b.target.key(),
                    b.target.hw_tier().key(),
                    b.model_bytes,
                    caps.cpu_cores,
                    caps.cpu_mhz,
                    caps.crowd_scale(),
                    caps.particle_scale(),
                    b.draws,
                    b.tris(),
                    b.tnl.verts,
                    b.tnl.culled,
                    b.billboards,
                    b.lod,
                    b.lod_tris,
                    b.rsp_draws,
                    b.rsp_tris,
                    b.cpu_draws,
                    reasons.join(","),
                    b.gpu_draws,
                    b.gpu_tris,
                    gpu_reasons.join(","),
                    b.pc_gpu_draws,
                    b.pc_gpu_tris,
                    pc_reasons.join(","),
                    wasted.join(","),
                    water.join(","),
                    paths.join(","),
                    b.web.calls,
                    b.web.pipelines,
                    b.web.switches,
                    trino_scene::budget::web_warnings(b)
                        .iter()
                        .map(|w| q(w))
                        .collect::<Vec<_>>()
                        .join(","),
                    b.n64_cpu_us(),
                    b.n64_rsp_us(),
                    b.n64_frame_us()
                )
            })
            .collect();
            format!("[{}]", items.join(","))
        };
        if after.is_empty() {
            println!("{}", json_of(&rows));
        } else {
            let report: Vec<String> = reports
                .iter()
                .map(|(t, r)| {
                    let r = serde_json::to_string(r).unwrap_or_else(|_| "null".into());
                    format!("\"{}\":{r}", t.key())
                })
                .collect();
            println!(
                "{{\"before\":{},\"after\":{},\"report\":{{{}}}}}",
                json_of(&rows),
                json_of(&after),
                report.join(",")
            );
        }
        return ExitCode::SUCCESS;
    }
    match &from {
        None => println!("{file}: from the scene camera"),
        Some(_) => println!("{file}: from the camera {spec}"),
    }
    // "3 fog (pond, river, ...)": a reason with the entities it holds back.
    let reason = |b: &trino_scene::budget::FrameBudget, label: &str, n: u32| {
        let names = b.off_path(label);
        let shown: Vec<&str> = names.iter().copied().take(4).collect();
        let more = if names.len() > 4 { ", ..." } else { "" };
        format!("{n} {label} ({}{more})", shown.join(", "))
    };
    for (n, b) in rows.iter().chain(&after).enumerate() {
        if n == rows.len() {
            println!("with the scene's products:");
            for (target, report) in &reports {
                for stage in &report.stages {
                    println!(
                        "  {:4} {}: {} inputs, {} -> {} tris, {} -> {} draws, {} bytes",
                        target.key(),
                        stage.stage,
                        stage.inputs,
                        stage.tris_in,
                        stage.tris_out,
                        stage.draws_before,
                        stage.draws_after,
                        stage.bytes
                    );
                    for decision in &stage.decisions {
                        println!("       {decision}");
                    }
                }
            }
        }
        println!(
            "  {:4} {} draws, {} tris, {} billboards, LOD full/light/imp/cull {:?}",
            b.target.key(),
            b.draws,
            b.tris(),
            b.billboards,
            b.lod
        );
        if let Some(line) = trino_scene::budget::lod_line(b) {
            println!("       {line}");
        }
        // The tier's hardware and the models' share of its RAM (#54).
        if let Some(line) = trino_scene::budget::hardware_line(b.target) {
            println!("       {line}");
        }
        if let Some(line) = trino_scene::budget::ram_line(b) {
            println!("       {line}");
        }
        if let Some(line) = trino_scene::budget::light_line(b) {
            println!("       {line}");
            if !b.lights.lit.is_empty() {
                println!("       lit by: {}", b.lights.lit.join(", "));
            }
        }
        if let Some(line) = trino_scene::budget::shadow_line(b) {
            println!("       {line}");
        }
        if let Some(line) = trino_scene::budget::stereo_line(b) {
            println!("       {line}");
        }
        if let Some(line) = trino_scene::budget::outline_line(b) {
            println!("       {line}");
        }
        if b.target.base() == Target::N64 {
            for line in trino_scene::budget::water_palette_lines(b) {
                println!("       {line}");
            }
        }
        if b.target.base() == Target::N64 {
            println!(
                "       N64 ≈{:.1} ms ({:.0}% of 30 fps): CPU {:.1} ms on {} draws, RSP {:.1} ms on {} draws",
                b.n64_frame_us() as f32 / 1000.0,
                b.n64_frame_percent(),
                b.n64_cpu_us() as f32 / 1000.0,
                b.cpu_draws,
                b.n64_rsp_us() as f32 / 1000.0,
                b.rsp_draws
            );
            if !b.off_rsp.is_empty() {
                let r: Vec<String> = b
                    .off_rsp
                    .iter()
                    .map(|(r, n)| reason(b, r.label(), *n))
                    .collect();
                println!("       off the RSP fast path: {}", r.join(", "));
            }
            for line in trino_scene::budget::water_lines(b, &tmem) {
                println!("       {line}");
            }
        }
        if b.target == Target::Pc {
            println!("       {}", trino_scene::budget::pc_gpu_line(b));
            if !b.off_pc_gpu.is_empty() {
                let r: Vec<String> = b
                    .off_pc_gpu
                    .iter()
                    .map(|(r, n)| reason(b, r.label(), *n))
                    .collect();
                println!("       off the PC GPU path: {}", r.join(", "));
            }
        }
        if b.target == Target::Web {
            println!(
                "       {}",
                trino_scene::budget::pc_gpu_line(b).replacen("PC", "Web", 1)
            );
            println!("       {}", trino_scene::budget::web_line(b));
            for w in trino_scene::budget::web_warnings(b) {
                println!("       warning: {w}");
            }
        }
        if b.target.base() == Target::N3ds {
            println!(
                "       3DS: GPU T&L on {} draws ({} tris), CPU on {} draws",
                b.gpu_draws, b.gpu_tris, b.cpu_draws
            );
            if !b.off_gpu.is_empty() {
                let r: Vec<String> = b
                    .off_gpu
                    .iter()
                    .map(|(r, n)| reason(b, r.label(), *n))
                    .collect();
                println!("       off the GPU path: {}", r.join(", "));
            }
        }
        // The scene as authored: its products have no row of their own.
        if let Some((_, Some(t))) = texel.get(n) {
            let platform = trino_asset_pipeline::Platform::of(b.target);
            let lines = t.model_lines(usize::MAX, &|l| {
                periods.borrow_mut().get(&assets, &manifest, l, platform)
            });
            println!(
                "       texel density: {} of {} textured surfaces off target",
                t.off_target().len(),
                t.surfaces.iter().filter(|s| s.verdict.is_some()).count()
            );
            for line in lines {
                println!("         {line}");
            }
        }
        if !b.wasted.is_empty() {
            println!(
                "       sent but unseen ({}): {}",
                b.wasted.len(),
                b.wasted.join(", ")
            );
        }
    }
    ExitCode::SUCCESS
}

/// A platform's off-target surfaces (worst first) for `scene budget --json`.
fn texel_json(t: &texel::SceneSurfaces) -> String {
    let list: Vec<serde_json::Value> = t
        .off_target()
        .into_iter()
        .map(|s| {
            serde_json::json!({
                "entity": s.entity,
                "model": s.model,
                "submesh": s.submesh,
                "use": s.use_.label(),
                "texture": s.texture,
                "palette": s.palette,
                "width": s.size.0,
                "height": s.size.1,
                "px_per_m": s.spread.median,
                "target": s.target,
                "verdict": s.verdict.map(|v| v.label()),
                "screen_px": s.screen_px,
            })
        })
        .collect();
    serde_json::Value::Array(list).to_string()
}

/// Each sprite's N64 TMEM bytes (by handle), from its master's size and
/// its manifest `n64` format (`None`: a palette or an unknown format).
fn n64_tmem(
    assets: &Path,
    manifest: &trino_asset_pipeline::Manifest,
) -> std::collections::HashMap<u32, Option<u32>> {
    manifest
        .sprites
        .iter()
        .filter_map(|(name, d)| {
            let src = trino_asset_pipeline::resolve_source(
                assets,
                trino_asset_pipeline::Platform::N64,
                &d.file,
            )
            .ok()?;
            let file = std::fs::File::open(src).ok()?;
            let info = png::Decoder::new(std::io::BufReader::new(file))
                .read_info()
                .ok()?;
            let (w, h) = (info.info().width, info.info().height);
            let format = d.formats.get("n64").map_or("RGBA5551", String::as_str);
            Some((
                trino_core::asset_id(&format!("sprites/{name}")),
                trino_scene::budget::tmem_bytes(w, h, format),
            ))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_reports_a_manifest_that_does_not_load() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("assets")).unwrap();
        let passes = |extra: &str| {
            let text = format!("version = 1\n[sprites.wall]\nfile = \"wall.png\"\n{extra}");
            std::fs::write(tmp.path().join("assets/manifest.toml"), text).unwrap();
            format!("{:?}", check(tmp.path(), &[])) == format!("{:?}", ExitCode::SUCCESS)
        };
        assert!(passes("mipmaps = true\nmip_alpha = \"data\"\n"));
        assert!(!passes("mipmaps = true\nmip_alpha = \"height\"\n"));
        assert!(!passes("mip_alpha = \"data\"\n"), "no chain to average");
        // A project without a manifest still checks its scenes.
        std::fs::remove_file(tmp.path().join("assets/manifest.toml")).unwrap();
        let code = check(tmp.path(), &[]);
        assert_eq!(format!("{code:?}"), format!("{:?}", ExitCode::SUCCESS));
    }

    #[test]
    fn check_flags_models_a_platform_does_not_bake() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("assets")).unwrap();
        std::fs::write(
            tmp.path().join("assets/manifest.toml"),
            "version = 1\n[models.big]\nfile = \"big.glb\"\nplatforms = [\"pc\"]\n\
             [models.small]\nfile = \"small.glb\"\n",
        )
        .unwrap();
        let mut scene = Scene::new("s");
        let mut e = trino_scene::Entity::new("statue")
            .with_model(trino_scene::ModelComponent::new("models/big"));
        let lib = Library::default();
        let platform_problems = |scene: &Scene| -> Vec<String> {
            let mut check = Checker::new(tmp.path(), &lib);
            check.scene(Path::new("s.scene.ron"), scene);
            let all = check.report.problems.into_iter();
            all.inspect(|p| assert_eq!(p.entity.as_deref(), Some(&[0][..]), "{p}"))
                .map(|p| p.message)
                .collect()
        };
        scene.entities.push(e.clone());
        let problems = platform_problems(&scene);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].contains("on N64") && problems[1].contains("on 3DS"));
        assert!(problems[0].contains("give the entity a n64 variant"));

        // Variants for both consoles fix it.
        let small = trino_scene::Variant {
            model: Some("models/small".into()),
            ..Default::default()
        };
        e.platforms.n64 = Some(small.clone());
        e.platforms.n3ds = Some(small);
        scene.entities[0] = e.clone();
        assert!(platform_problems(&scene).is_empty());

        // A tier's own variant is checked on that tier.
        e.platforms.n64_expanded = Some(trino_scene::Variant {
            model: Some("models/big".into()),
            ..Default::default()
        });
        scene.entities[0] = e;
        let problems = platform_problems(&scene);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].contains("on N64+Pak"));
        assert!(problems[0].contains("give the entity a n64_expanded variant"));
    }
}
