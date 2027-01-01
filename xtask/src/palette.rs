//! `cargo xtask palette list|inspect|check [--json]` — the surface palettes of
//! a project (issue #367, ADR 0123).
//!
//! `list`: every `[palettes.*]` of the manifest, its surfaces and tint groups,
//! and the models and materials that name it.
//!
//! `inspect <surfaces/x> [--platform pc|web]`: each surface by index, with the
//! mean color the consoles bake, and the texture memory of the two arrays.
//!
//! `check`: reads every palette and every texture it names, for every platform
//! (a platform may override a master); fails naming what is wrong.

use std::path::Path;
use std::process::ExitCode;

use serde_json::{Value, json};
use trino_asset_pipeline::palette::{load_def, mean_color, texture_bytes, textures};
use trino_asset_pipeline::{Manifest, Platform};
use trino_core::palette::array_layers;

const USAGE: &str = "xtask: usage:
  cargo xtask palette list [--json]
  cargo xtask palette inspect <surfaces/x> [--platform pc|web] [--json]
  cargo xtask palette check [--json]";

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    let json = args.contains(&"--json");
    let mut rest: Vec<&str> = args.iter().copied().filter(|a| *a != "--json").collect();
    let mut platform = Platform::Pc;
    if let Some(at) = rest.iter().position(|a| *a == "--platform") {
        match rest.get(at + 1).and_then(|p| Platform::parse(p)) {
            Some(p @ (Platform::Pc | Platform::Web)) => platform = p,
            _ => {
                eprintln!("xtask: --platform needs pc or web (the consoles keep mean colors)");
                return ExitCode::FAILURE;
            }
        }
        rest.drain(at..at + 2);
    }
    let manifest = match Manifest::load(&root.join("assets/manifest.toml")) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let out = match rest.as_slice() {
        ["list"] => list(root, &manifest),
        ["inspect", logical] => inspect(root, &manifest, platform, logical),
        ["check"] => check(root, &manifest),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    match out {
        Ok((value, text)) => {
            if json {
                println!("{value:#}");
            } else {
                print!("{text}");
            }
            let failed = value["ok"] == Value::Bool(false);
            ExitCode::from(u8::from(failed))
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

type Out = Result<(Value, String), String>;

fn logicals(manifest: &Manifest) -> impl Iterator<Item = String> + '_ {
    manifest.palettes.keys().map(|n| format!("surfaces/{n}"))
}

/// The models of the manifest and the material files that name `logical`.
fn users(root: &Path, manifest: &Manifest, logical: &str) -> (Vec<String>, Vec<String>) {
    let models = manifest
        .models
        .iter()
        .filter(|(_, m)| m.palette.as_deref() == Some(logical))
        .map(|(n, _)| format!("models/{n}"))
        .collect();
    let library = trino_scene::Library::load(root);
    let materials = library
        .materials
        .iter()
        .filter(|(_, m)| m.palette.as_ref().is_some_and(|p| p.set == logical))
        .map(|(n, _)| n.clone())
        .collect();
    (models, materials)
}

fn list(root: &Path, manifest: &Manifest) -> Out {
    let assets = root.join("assets");
    let (mut out, mut text) = (Vec::new(), String::new());
    for logical in logicals(manifest) {
        let (def, file) = load_def(&assets, manifest, &logical)?;
        let (models, materials) = users(root, manifest, &logical);
        let tints: Vec<&str> = def.tints.iter().map(|t| t.name.as_str()).collect();
        text += &format!(
            "{logical}: {} surfaces, tints [{}], {} models, {} materials ({file})\n",
            def.entries.len(),
            tints.join(", "),
            models.len(),
            materials.len()
        );
        out.push(json!({
            "palette": logical,
            "file": file,
            "surfaces": def.entries.len(),
            "tints": tints,
            "models": models,
            "materials": materials,
        }));
    }
    if out.is_empty() {
        text = "no [palettes.*] in assets/manifest.toml\n".into();
    }
    Ok((json!({ "ok": true, "palettes": out }), text))
}

fn inspect(root: &Path, manifest: &Manifest, platform: Platform, logical: &str) -> Out {
    let assets = root.join("assets");
    let (def, file) = load_def(&assets, manifest, logical)?;
    let read = textures(&assets, manifest, platform, logical, &def)?;
    let bytes = texture_bytes(&assets, manifest, platform, logical)?;
    let (width, height) = (read.width, read.height);
    let layers = array_layers(def.entries.len());
    let mut text = format!(
        "{logical} ({file}): {} surfaces, {layers} layers of {width}x{height} {}, {bytes} bytes \
         of texture memory\n",
        def.entries.len(),
        def.color_format,
    );
    let mut entries = Vec::new();
    for (e, color) in def.by_index().into_iter().zip(&read.color) {
        let [r, g, b] = mean_color(color);
        let mean = format!("#{r:02x}{g:02x}{b:02x}");
        text += &format!(
            "  {:>2} {:<16} tint {:<10} uv x{} gloss {} mean {mean}{}{}\n",
            e.index,
            e.name,
            e.tint.as_deref().unwrap_or("-"),
            e.uv_scale,
            e.gloss,
            if e.untile { " untile" } else { "" },
            if e.project { " project" } else { "" },
        );
        entries.push(json!({
            "index": e.index,
            "name": e.name,
            "color": e.color,
            "tint": e.tint,
            "uv_scale": e.uv_scale,
            "gloss": e.gloss,
            "untile": e.untile,
            "project": e.project,
            "mean": mean,
        }));
    }
    let tints: Vec<Value> = def
        .tints
        .iter()
        .map(|t| json!({ "name": t.name, "color": t.color }))
        .collect();
    for t in &def.tints {
        text += &format!("  tint {} = {}\n", t.name, t.color);
    }
    if let Some(dirt) = &def.dirt {
        text += &format!("  dirt {dirt}, x{} per metre\n", def.dirt_scale);
    }
    let value = json!({
        "ok": true,
        "palette": logical,
        "file": file,
        "width": width,
        "height": height,
        "layers": layers,
        "format": def.color_format,
        "texture_bytes": bytes,
        "dirt": def.dirt,
        "tints": tints,
        "surfaces": entries,
    });
    Ok((value, text))
}

fn check(root: &Path, manifest: &Manifest) -> Out {
    let assets = root.join("assets");
    let (mut problems, mut count) = (Vec::new(), 0);
    for logical in logicals(manifest) {
        count += 1;
        let (def, _) = match load_def(&assets, manifest, &logical) {
            Ok(d) => d,
            Err(e) => {
                problems.push(e);
                continue;
            }
        };
        for platform in Platform::ALL {
            if let Err(e) = textures(&assets, manifest, platform, &logical, &def)
                && !problems.contains(&e)
            {
                problems.push(e);
            }
        }
    }
    let mut text: String = problems.iter().map(|p| format!("error: {p}\n")).collect();
    if problems.is_empty() {
        text = format!("{count} palettes: ok\n");
    }
    let value = json!({ "ok": problems.is_empty(), "palettes": count, "problems": problems });
    Ok((value, text))
}
