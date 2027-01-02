//! `cargo xtask foliage` (issue #374, ADR 0130). `check
//! [file.foliage.ron ..]`: every rules file (default: all of
//! `assets/foliage/`) parses, is in range and names models the manifest
//! declares. `paint`, `take` and `info`: the hand paint of a scene's lawn,
//! the file and the strokes of the editor's brush
//! (`paint/<scene>/<entity>.plants.ron`). Non-zero exit on a problem.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{Value, json};
use trino_asset_pipeline::paint::{Tool, instance_path, named_in};
use trino_asset_pipeline::plant_paint::{
    Local, PLANTS_SUFFIX, PlantPaint, PlantStroke, pick_plant,
};
use trino_asset_pipeline::products::{self, Kind, Request, SourceMeshes, Stages};
use trino_scene::foliage::{FOLIAGE_DIR, FOLIAGE_SUFFIX, FoliageRules, Problem};
use trino_scene::{DrawItem, Target};

use crate::paint::{Project, entity_mut};

const USAGE: &str = "usage:
  cargo xtask foliage check [file.foliage.ron ...] [--json]
  cargo xtask foliage paint <scene.ron> <entity> --at \"x,z; x,z\" [--value V] [--radius R]
                           [--strength S] [--falloff F] [--tool paint|erase|smooth] [--json]
  cargo xtask foliage take <scene.ron> <entity> --at \"x,z; x,z\" [--radius R] [--json]
  cargo xtask foliage info <scene.ron> [entity] [--json]

<entity> is a lawn: the name path of an entity with `foliage`. --at is a way
in world x and z, one stroke of the brush along it (paint), or the points a
plant is taken out nearest to (take). V is the share of the rules' density, 0
(bare) to 1; --tool erase takes the paint off again.";

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    let (command, rest) = match args {
        ["check", rest @ ..] => ("check", rest),
        [command @ ("paint" | "take" | "info"), rest @ ..] => (*command, rest),
        _ => {
            eprintln!("xtask: {USAGE}");
            return ExitCode::FAILURE;
        }
    };
    if command != "check" {
        return brush(root, command, rest);
    }
    let json = rest.contains(&"--json");
    let files: Vec<PathBuf> = rest
        .iter()
        .filter(|a| **a != "--json")
        .map(|a| root.join(a))
        .collect();
    let files = if files.is_empty() {
        rules_files(root)
    } else {
        files
    };
    let manifest = trino_asset_pipeline::Manifest::load(&root.join("assets/manifest.toml"));
    let manifest = match manifest {
        Ok(m) => m,
        Err(e) => {
            eprintln!("xtask: {e}");
            return ExitCode::FAILURE;
        }
    };
    let has = |model: &str| {
        model
            .strip_prefix("models/")
            .is_some_and(|name| manifest.models.contains_key(name))
    };
    let checked: Vec<(String, Vec<Problem>)> = files
        .iter()
        .map(|path| {
            let shown = path.strip_prefix(root).unwrap_or(path);
            let shown = shown.to_string_lossy().replace('\\', "/");
            (shown, check(path, has))
        })
        .collect();
    let failed = checked.iter().any(|(_, p)| !p.is_empty());
    if json {
        let files: Vec<_> = checked
            .iter()
            .map(|(file, problems)| json!({ "file": file, "problems": problems }))
            .collect();
        println!("{}", json!({ "ok": !failed, "files": files }));
    } else {
        for (file, problems) in &checked {
            if problems.is_empty() {
                println!("{file}: ok");
            }
            for p in problems {
                println!("{file}: {p}");
            }
        }
        if checked.is_empty() {
            println!("no rules files in {FOLIAGE_DIR}/");
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// `paint`, `take` and `info`.
fn brush(root: &Path, command: &str, args: &[&str]) -> ExitCode {
    let mut args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let as_json = crate::web::take_flag(&mut args, "--json");
    match hand(root, command, &mut args) {
        Ok((text, value)) => {
            if as_json {
                println!("{value}");
            } else {
                println!("{text}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            if as_json {
                println!("{}", json!({ "error": e }));
            } else {
                eprintln!("{e}");
            }
            ExitCode::FAILURE
        }
    }
}

/// `--at "x,z; x,z"`.
fn way(text: &str) -> Result<Vec<(f32, f32)>, String> {
    let points: Vec<(f32, f32)> = text
        .split(';')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (x, z) = p
                .split_once(',')
                .ok_or_else(|| format!("--at `{p}` is not `x,z`"))?;
            let number = |v: &str| {
                v.trim()
                    .parse::<f32>()
                    .ok()
                    .filter(|v| v.abs() <= 100_000.0)
                    .ok_or_else(|| format!("--at `{p}` is not `x,z` in metres"))
            };
            Ok((number(x)?, number(z)?))
        })
        .collect::<Result<_, String>>()?;
    if points.is_empty() {
        return Err("--at names no point".into());
    }
    Ok(points)
}

fn number(text: Option<String>, option: &str, or: f32, range: (f32, f32)) -> Result<f32, String> {
    let Some(text) = text else { return Ok(or) };
    text.parse::<f32>()
        .ok()
        .filter(|v| (range.0..=range.1).contains(v))
        .ok_or_else(|| format!("{option} {text}: {} to {}", range.0, range.1))
}

fn hand(root: &Path, command: &str, args: &mut Vec<String>) -> Result<(String, Value), String> {
    let take = crate::web::take_value;
    let at = take(args, "--at")?;
    let value = take(args, "--value")?;
    let radius = take(args, "--radius")?;
    let strength = take(args, "--strength")?;
    let soft = take(args, "--falloff")?;
    let tool = take(args, "--tool")?;
    if let Some(unknown) = args.iter().find(|a| a.starts_with("--")) {
        return Err(format!("unknown option `{unknown}`\n{USAGE}"));
    }
    let rest: Vec<&str> = args.iter().map(String::as_str).collect();
    let (scene, entity) = match rest.as_slice() {
        [scene] if command == "info" => (*scene, None),
        [scene, entity] => (*scene, Some(*entity)),
        _ => return Err(USAGE.to_string()),
    };
    let project = Project::open(root, scene)?;
    if command == "info" {
        return info(&project, entity);
    }
    let entity = entity.ok_or_else(|| USAGE.to_string())?;
    let item = lawn(&project, entity)?;
    let way = way(&at.ok_or_else(|| format!("{command} needs --at"))?)?;
    let (path, named) = hand_path(&project, item);
    let mut paint = load(&project, &path)?.unwrap_or_default();
    let local = Local::new(&item.matrix);
    let y = item.matrix.transform_point(trino_core::Vec3::ZERO).y;
    let said = if command == "take" {
        let radius = number(radius, "--radius", 0.5, (0.01, 8.0))?;
        let mut plants = plants(&project, item)?;
        let mut taken = 0;
        for (x, z) in way {
            let Some((plant, r)) = pick_plant(&plants, x, z, radius) else {
                continue;
            };
            plants.retain(|&p| p != plant);
            if paint.take(local.point(plant), local.length(r)) {
                taken += 1;
            }
        }
        if taken == 0 {
            return Err(format!("no plant of `{entity}` within {radius} m of --at"));
        }
        format!("{taken} plant(s) taken out")
    } else {
        let radius = number(radius, "--radius", 0.75, (0.01, 20.0))?;
        let strength = number(strength, "--strength", 1.0, (0.0, 1.0))?;
        let soft = number(soft, "--falloff", 0.5, (0.0, 1.0))?;
        let value = number(value, "--value", 0.0, (0.0, 1.0))?;
        let tool = match tool.as_deref() {
            None | Some("paint") => Tool::Paint,
            Some("erase") => Tool::Erase,
            Some("smooth") => Tool::Smooth,
            Some(other) => return Err(format!("--tool {other}: paint, erase or smooth")),
        };
        let mut stroke = PlantStroke::new(&paint, tool, (value * 255.0).round() as u8);
        let radius_local = local.length(radius);
        let mut changed = false;
        let mut from = way[0];
        for &(x, z) in &way {
            // Dabs close enough that the way leaves no gap.
            let far = ((x - from.0).powi(2) + (z - from.1).powi(2)).sqrt();
            let steps = (far / (radius * 0.25)).ceil().clamp(1.0, 4096.0) as u32;
            for k in 1..=steps {
                let t = k as f32 / steps as f32;
                let (a, b) = (from.0 + (x - from.0) * t, from.1 + (z - from.1) * t);
                let center = local.point(trino_core::Vec3::new(a, y, b));
                changed |= stroke.dab(&mut paint, center, radius_local, soft, strength);
            }
            from = (x, z);
        }
        if !changed {
            return Err("the stroke changes nothing".into());
        }
        format!(
            "painted ({} cells, {} plants out)",
            paint.cells().count(),
            paint.out.len()
        )
    };
    store(&project, &path, &paint)?;
    if !named {
        name_hand(&project, item, &path)?;
    }
    let text = format!("{entity}: {said}, {path}{PLANTS_SUFFIX}");
    let value = json!({
        "entity": entity,
        "file": format!("{path}{PLANTS_SUFFIX}"),
        "cells": paint.cells().count(),
        "out": paint.out.len(),
    });
    Ok((text, value))
}

/// The entity `name` with `foliage`.
fn lawn<'a>(project: &'a Project, name: &str) -> Result<&'a DrawItem, String> {
    let grows = |i: &&DrawItem| i.art.as_ref().is_some_and(|a| a.foliage.is_some());
    (project.resolved.items.iter())
        .filter(grows)
        .find(|i| i.name == name)
        .ok_or_else(|| {
            let lawns: Vec<&str> = (project.resolved.items.iter())
                .filter(grows)
                .map(|i| i.name.as_str())
                .collect();
            match lawns.is_empty() {
                true => format!("{} has no `foliage`", project.file.display()),
                false => format!("no lawn `{name}`: there is {}", lawns.join(", ")),
            }
        })
}

fn painted_path(item: &DrawItem) -> Option<&str> {
    item.art.as_ref()?.foliage.as_ref()?.paint.as_deref()
}

/// The paint file of a lawn, and whether the scene names it: its own, as the
/// editor's brush picks it.
fn hand_path(project: &Project, item: &DrawItem) -> (String, bool) {
    if let Some(path) = painted_path(item) {
        return (path.to_string(), true);
    }
    let wanted = format!("paint/{}/{}", project.name, item.name.replace('/', "."));
    let taken = |p: &str| {
        (project.resolved.items.iter()).any(|i| painted_path(i) == Some(p))
            || named_in(&project.others, p)
    };
    let exists = |p: &str| project.root.join(format!("{p}{PLANTS_SUFFIX}")).exists();
    (instance_path(None, &wanted, taken, exists), false)
}

fn load(project: &Project, path: &str) -> Result<Option<PlantPaint>, String> {
    let file = project.root.join(format!("{path}{PLANTS_SUFFIX}"));
    match std::fs::read_to_string(&file) {
        Ok(text) => PlantPaint::parse(&text)
            .map(Some)
            .map_err(|e| format!("{}: {e}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

fn store(project: &Project, path: &str, paint: &PlantPaint) -> Result<(), String> {
    let file = project.root.join(format!("{path}{PLANTS_SUFFIX}"));
    let dir = file.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    std::fs::write(&file, paint.write()).map_err(|e| format!("{}: {e}", file.display()))
}

/// Put `paint:` on the lawn, comments and layout kept.
fn name_hand(project: &Project, item: &DrawItem, path: &str) -> Result<(), String> {
    let by_hand = |why: &str| {
        format!(
            "{why}: add `paint: Some(\"{path}\")` to the `foliage` of `{}` yourself",
            item.name
        )
    };
    if !project.level.parts.is_empty() {
        return Err(by_hand("the scene is a level of several files"));
    }
    let mut scene = project.scene.clone();
    let written = project.scene.draw_name(&item.owner).as_deref() == Some(item.name.as_str());
    let lawn = entity_mut(&mut scene, &item.owner)
        .filter(|_| written)
        .and_then(|e| e.foliage.as_mut())
        .ok_or_else(|| by_hand("the lawn is not written in the scene"))?;
    lawn.paint = Some(path.to_string());
    let disk = std::fs::read_to_string(&project.file)
        .map_err(|e| format!("{}: {e}", project.file.display()))?;
    std::fs::write(&project.file, scene.to_ron_over(&disk))
        .map_err(|e| format!("{}: {e}", project.file.display()))
}

/// Where the lawn's plants stand now (world), as the PC draws them.
fn plants(project: &Project, item: &DrawItem) -> Result<Vec<trino_core::Vec3>, String> {
    let assets = project.root.join("assets");
    let meshes = SourceMeshes::new(
        &assets,
        trino_asset_pipeline::Platform::Pc,
        &project.manifest,
    );
    let relative = project
        .file
        .strip_prefix(&project.root)
        .unwrap_or(&project.file);
    let relative = relative.to_string_lossy().replace('\\', "/");
    let scene = products::scene_name(&project.manifest, &relative);
    let lib = crate::scene::load_library(&project.root);
    let request = Request {
        scene,
        target: Target::Pc,
        lib: &lib,
        manifest: &project.manifest,
        meshes: &meshes,
        stages: Stages::ALL,
        cancel: None,
    };
    let made = products::generate(&project.resolved, &request);
    if let Some(p) = made.problems.first() {
        return Err(p.message.clone());
    }
    // (The blob of the lawn: the nth of its name.)
    let nth = (project.resolved.items.iter())
        .take_while(|i| !std::ptr::eq(*i, item))
        .filter(|i| i.name == item.name && painted_like(i))
        .count();
    let name = products::gen_name(scene, Kind::Foliage, &format!("{}|{nth}", item.name));
    let blob = made.blobs.iter().find(|b| b.name == name);
    let Some(blob) = blob else {
        return Err(format!("`{}` grows no plant", item.name));
    };
    let read = trino_core::foliage::Foliage::parse(&blob.bytes).map_err(|e| format!("{e:?}"))?;
    let mut plants = Vec::new();
    for patch in read.patches() {
        for run in patch.runs() {
            plants.extend(run.plants().map(|p| p.pos));
        }
    }
    Ok(plants)
}

fn painted_like(item: &DrawItem) -> bool {
    item.art.as_ref().is_some_and(|a| a.foliage.is_some())
}

fn info(project: &Project, entity: Option<&str>) -> Result<(String, Value), String> {
    let items: Vec<&DrawItem> = match entity {
        Some(e) => vec![lawn(project, e)?],
        None => (project.resolved.items.iter())
            .filter(|i| painted_like(i))
            .collect(),
    };
    let mut lines = Vec::new();
    let mut rows = Vec::new();
    for item in items {
        let Some(path) = painted_path(item) else {
            lines.push(format!("{}: not painted", item.name));
            rows.push(json!({ "entity": item.name }));
            continue;
        };
        let file = format!("{path}{PLANTS_SUFFIX}");
        let Some(paint) = load(project, path)? else {
            lines.push(format!("{}: {file} is missing", item.name));
            rows.push(json!({ "entity": item.name, "file": file, "missing": true }));
            continue;
        };
        let bare = paint.cells().filter(|c| c.2 == 0).count();
        lines.push(format!(
            "{}: {file}, {} cells of {} m ({bare} bare), {} plants out",
            item.name,
            paint.cells().count(),
            paint.cell,
            paint.out.len()
        ));
        rows.push(json!({
            "entity": item.name,
            "file": file,
            "cell": paint.cell,
            "cells": paint.cells().count(),
            "bare": bare,
            "out": paint.out.len(),
        }));
    }
    if rows.is_empty() {
        lines.push("this scene has no `foliage`".to_string());
    }
    Ok((lines.join("\n"), json!({ "lawns": rows })))
}

/// The project's rules files, sorted.
fn rules_files(root: &Path) -> Vec<PathBuf> {
    let Ok(dir) = std::fs::read_dir(root.join(FOLIAGE_DIR)) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = dir
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.to_string_lossy().ends_with(FOLIAGE_SUFFIX))
        .collect();
    files.sort();
    files
}

fn check(path: &Path, has: impl Fn(&str) -> bool) -> Vec<Problem> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            return vec![Problem {
                at: "file".to_string(),
                message: e.to_string(),
            }];
        }
    };
    match FoliageRules::from_ron(&text) {
        Ok(rules) => rules.missing_models(has),
        Err(problems) => problems,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_names_the_file_and_what_is_wrong() {
        let dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/test-projects/foliage-check");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("lawn.foliage.ron");
        let problems = |text: &str| {
            std::fs::write(&file, text).unwrap();
            check(&file, |m| m == "models/grass")
        };
        assert_eq!(
            problems(r#"(species: [(model: "models/grass", per_m2: 2.0)])"#),
            []
        );
        let p = problems(r#"(species: [(model: "models/moss", per_m2: 2.0)])"#);
        assert_eq!(p[0].at, "species[0].model", "{p:?}");
        assert!(p[0].message.contains("models/moss"), "{p:?}");
        assert_eq!(problems("(species: [").len(), 1);
        assert_eq!(check(&dir.join("none.foliage.ron"), |_| true)[0].at, "file");
    }

    /// The engine's own rules files pass.
    #[test]
    fn the_engines_rules_files_pass() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let files = rules_files(&root);
        assert!(!files.is_empty());
        assert_eq!(run(&root, &["check"]), ExitCode::SUCCESS);
    }
}
