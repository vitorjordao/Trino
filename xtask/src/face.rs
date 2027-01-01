//! `cargo xtask face <list|check|shot>` — faces as text (issue #397, ADR 0117).
//!
//! - `face list [--dir <project>] [--json]`: every `assets/art/<name>.face.ron`.
//! - `face check [name..] [--platform pc|n64|3ds|web] [--dir <project>] [--json]`:
//!   checks joints, sprites, required names, clip events and N64 cell TMEM
//!   (`<= 32x32` CI4 or exact TMEM bytes), then bakes `TFAC` per platform.
//! - `face shot <name> [--expr joy=1,a=0.5] [--look yaw,pitch]
//!   [--platform pc|n64|3ds|web] [--size WxH] [--out x.png] [--sheet]
//!   [--dir <project>] [--json]`: renders the model on the headless renderer
//!   framed on the head joint; `--sheet` renders every expression in a labeled
//!   grid.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::json;
use trino_asset_pipeline::model::{MeshData, bake_model, joint_names};
use trino_asset_pipeline::{Manifest, Platform, face as pipeline_face, resolve_source, texture};
use trino_core::math3d::Quat;
use trino_core::render3d::{Camera3, DEFAULT_LIGHT, Light, Mesh};
use trino_core::{
    Color, ExprId, Face, FaceRig, FaceTier, Mat34, Material, ModelId, ModelParams, Renderer,
    Shading, SpriteId, Vec3,
};
use trino_render_wgpu::{PcRenderer, SimProfile};
use trino_scene::face::{self as scene_face, FaceDef};

const USAGE: &str = "xtask: usage:
  cargo xtask face list [--dir <project>] [--json]
  cargo xtask face check [name..] [--platform pc|n64|3ds|web] [--dir <project>] [--json]
  cargo xtask face shot <name> [--expr joy=1,a=0.5] [--look yaw,pitch] [--platform pc|n64|3ds|web] [--size WxH] [--out x.png] [--sheet] [--dir <project>] [--json]";

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    let json = args.contains(&"--json");
    let sheet = args.contains(&"--sheet");
    let mut dir: Option<PathBuf> = None;
    let mut names = Vec::new();
    let mut platform = None;
    let mut exprs: Option<String> = None;
    let mut look: Option<String> = None;
    let mut size: Option<(u32, u32)> = None;
    let mut out: Option<String> = None;

    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        match *a {
            "--json" | "--sheet" => {}
            "--dir" => dir = it.next().map(PathBuf::from),
            "--platform" => match it.next().and_then(|p| Platform::parse(p)) {
                Some(p) => platform = Some(p),
                None => return fail("--platform needs pc, n64, 3ds or web", json),
            },
            "--expr" => exprs = it.next().map(|s| s.to_string()),
            "--look" => look = it.next().map(|s| s.to_string()),
            "--out" => out = it.next().map(|s| s.to_string()),
            "--size" => match it.next().and_then(|s| parse_size(s)) {
                Some(s) => size = Some(s),
                None => return fail("--size needs WxH (e.g. 256x256)", json),
            },
            flag if flag.starts_with("--") => {
                return fail(&format!("unknown flag `{flag}`\n{USAGE}"), json);
            }
            arg => names.push(arg.to_string()),
        }
    }

    let project_root = dir.as_deref().unwrap_or(root);
    match args.first().copied() {
        Some("list") => list(project_root, json),
        Some("check") => check(project_root, &names, platform, json),
        Some("shot") => {
            let Some(name) = names.first() else {
                return fail(&format!("shot needs <name>\n{USAGE}"), json);
            };
            let parsed_exprs = match exprs.as_deref() {
                Some(s) => match parse_exprs(s) {
                    Ok(v) => v,
                    Err(e) => return fail(&e, json),
                },
                None => Vec::new(),
            };
            let parsed_look = match look.as_deref() {
                Some(s) => match parse_look(s) {
                    Ok(v) => Some(v),
                    Err(e) => return fail(&e, json),
                },
                None => None,
            };
            shot(
                project_root,
                name,
                &parsed_exprs,
                parsed_look,
                platform.unwrap_or(Platform::Pc),
                size,
                out.as_deref(),
                sheet,
                json,
            )
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn parse_size(s: &str) -> Option<(u32, u32)> {
    let (w, h) = s.split_once('x')?;
    let (w, h) = (w.parse::<u32>().ok()?, h.parse::<u32>().ok()?);
    (w > 0 && h > 0).then_some((w, h))
}

fn parse_exprs(s: &str) -> Result<Vec<(String, f32)>, String> {
    let mut out = Vec::new();
    for item in s.split(',').filter(|x| !x.trim().is_empty()) {
        let (name, val) = item
            .split_once('=')
            .ok_or_else(|| format!("--expr `{item}`: expected name=weight (e.g. joy=1,a=0.5)"))?;
        let name = name.trim();
        if name.is_empty() {
            return Err(format!("--expr `{item}`: empty expression name"));
        }
        let w: f32 = val
            .trim()
            .parse()
            .ok()
            .filter(|v: &f32| v.is_finite())
            .ok_or_else(|| format!("--expr `{item}`: weight must be a finite number"))?;
        out.push((name.to_string(), w));
    }
    Ok(out)
}

fn parse_look(s: &str) -> Result<(f32, f32), String> {
    let (y, p) = s
        .split_once(',')
        .ok_or_else(|| format!("--look `{s}`: expected yaw,pitch in degrees (e.g. 15,-5)"))?;
    let yaw: f32 = y
        .trim()
        .parse()
        .ok()
        .filter(|v: &f32| v.is_finite())
        .ok_or_else(|| format!("--look `{s}`: yaw must be a finite number"))?;
    let pitch: f32 = p
        .trim()
        .parse()
        .ok()
        .filter(|v: &f32| v.is_finite())
        .ok_or_else(|| format!("--look `{s}`: pitch must be a finite number"))?;
    Ok((yaw, pitch))
}

fn fail(msg: &str, json: bool) -> ExitCode {
    if json {
        println!("{}", json!({ "ok": false, "error": msg }));
    } else {
        eprintln!("xtask face: {msg}");
    }
    ExitCode::FAILURE
}

fn list(root: &Path, json_out: bool) -> ExitCode {
    let files = scene_face::face_files(root);
    let mut entries = Vec::new();
    for (name, path) in files {
        match FaceDef::load(&path) {
            Ok(def) => entries.push(json!({
                "name": name,
                "blob": scene_face::blob_path(&name),
                "model": def.model_path(),
                "poses": def.poses.len(),
                "eyes": def.eyes.len(),
                "mouth": def.mouth.len(),
                "distance": def.distance,
            })),
            Err(e) => entries.push(json!({
                "name": name,
                "error": e,
            })),
        }
    }
    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "ok": true, "faces": entries })).unwrap()
        );
    } else if entries.is_empty() {
        println!("no face files under {}/", scene_face::DIR);
    } else {
        for e in &entries {
            if let Some(err) = e["error"].as_str() {
                println!("{}: ERROR {err}", e["name"].as_str().unwrap_or("?"));
            } else {
                println!(
                    "{}: model={} poses={} eyes={} mouth={} distance={}",
                    e["name"].as_str().unwrap_or("?"),
                    e["model"].as_str().unwrap_or("?"),
                    e["poses"],
                    e["eyes"],
                    e["mouth"],
                    e["distance"]
                );
            }
        }
    }
    ExitCode::SUCCESS
}

fn check(root: &Path, names: &[String], platform: Option<Platform>, json_out: bool) -> ExitCode {
    let manifest = match Manifest::load(&root.join("assets/manifest.toml")) {
        Ok(m) => m,
        Err(e) => return fail(&e, json_out),
    };
    let targets: Vec<(String, PathBuf)> = if names.is_empty() {
        scene_face::face_files(root)
    } else {
        names
            .iter()
            .map(|n| {
                let p = Path::new(n);
                if p.extension().is_some() && p.exists() {
                    let stem = p
                        .file_name()
                        .and_then(|f| f.to_str())
                        .and_then(|f| f.strip_suffix(".face.ron"))
                        .unwrap_or(n)
                        .to_string();
                    (stem, p.to_path_buf())
                } else {
                    (n.clone(), scene_face::face_file(root, n))
                }
            })
            .collect()
    };

    let platforms: Vec<Platform> = match platform {
        Some(p) => vec![p],
        None => Platform::ALL.to_vec(),
    };
    let assets = root.join("assets");
    let sprites = pipeline_face::sprite_names(&manifest);
    let events = pipeline_face::events(&manifest);

    let mut all_ok = true;
    let mut reports = Vec::new();
    for (name, path) in &targets {
        let mut errors: Vec<String> = Vec::new();
        let mut warnings: Vec<String> = Vec::new();
        let mut missing_list: Vec<String> = Vec::new();
        let mut cell_reports = Vec::new();
        let mut baked_bytes = serde_json::Map::new();

        let def = match FaceDef::load(path) {
            Ok(d) => d,
            Err(e) => {
                all_ok = false;
                errors.push(e);
                reports.push(json!({
                    "name": name,
                    "ok": false,
                    "errors": errors,
                    "warnings": warnings,
                    "missing": missing_list,
                    "cells": cell_reports,
                    "bytes": baked_bytes,
                }));
                continue;
            }
        };

        // Resolve model facts on PC (or first active platform) for validation.
        let mut model = None;
        for &p in &platforms {
            match pipeline_face::model_facts(root, &manifest, p, &def) {
                Ok(Some(m)) => {
                    model = Some(m);
                    break;
                }
                Ok(None) => {}
                Err(e) => {
                    errors.push(e);
                    break;
                }
            }
        }

        for issue in scene_face::check(&def, model.as_ref(), Some(&sprites), &events) {
            if issue.error {
                errors.push(issue.text);
            } else {
                warnings.push(issue.text);
            }
        }
        missing_list = scene_face::missing(&def);

        // N64 cell TMEM check: <= 32x32 CI4 or report exact TMEM usage.
        if platforms.contains(&Platform::N64) || platform.is_none() {
            for sprite in def.sprites() {
                if !sprites.iter().any(|s| s == sprite) {
                    continue; // already reported as missing sprite error
                }
                match texture::inspect(&assets, sprite, &[Platform::N64]) {
                    Ok(rep) if !rep.is_empty() => {
                        let r = &rep[0];
                        let budget = r.memory_budget.unwrap_or(2048);
                        let fits_tmem = r.memory_bytes <= budget;
                        let fits_32_ci4 =
                            r.width <= 32 && r.height <= 32 && r.format.eq_ignore_ascii_case("CI4");
                        if !fits_tmem {
                            errors.push(format!(
                                "{sprite}: N64 {} {}x{} uses {} B of {} B TMEM (does not fit; \
                                 use <= 32x32 CI4)",
                                r.format, r.width, r.height, r.memory_bytes, budget
                            ));
                        } else if !fits_32_ci4 {
                            warnings.push(format!(
                                "{sprite}: N64 {} {}x{} ({}/{} B TMEM; <= 32x32 CI4 recommended)",
                                r.format, r.width, r.height, r.memory_bytes, budget
                            ));
                        }
                        cell_reports.push(json!({
                            "sprite": sprite,
                            "width": r.width,
                            "height": r.height,
                            "format": r.format,
                            "tmem_bytes": r.memory_bytes,
                            "tmem_budget": budget,
                            "fits_32_ci4": fits_32_ci4,
                            "fits_tmem": fits_tmem,
                        }));
                    }
                    Ok(_) => {}
                    Err(e) => errors.push(format!("{sprite}: N64 texture inspect failed: {e}")),
                }
            }
        }

        if errors.is_empty() {
            for &p in &platforms {
                match pipeline_face::bake(root, &manifest, p, &def) {
                    Ok(Some(bytes)) => {
                        baked_bytes.insert(p.key().to_string(), json!(bytes.len()));
                    }
                    Ok(None) => {}
                    Err(e) => errors.push(format!("{}: {e}", p.key())),
                }
            }
        }

        let ok = errors.is_empty();
        if !ok {
            all_ok = false;
        }
        reports.push(json!({
            "name": name,
            "model": def.model_path(),
            "ok": ok,
            "errors": errors,
            "warnings": warnings,
            "missing": missing_list,
            "cells": cell_reports,
            "bytes": baked_bytes,
        }));
    }

    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({ "ok": all_ok, "faces": reports })).unwrap()
        );
    } else if reports.is_empty() {
        println!("face check: no face files under {}/", scene_face::DIR);
    } else {
        for r in &reports {
            let name = r["name"].as_str().unwrap_or("?");
            let ok = r["ok"].as_bool().unwrap_or(false);
            let bytes = r["bytes"]
                .as_object()
                .map(|m| {
                    m.iter()
                        .map(|(k, v)| format!("{k}={v}B"))
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            println!(
                "face/{name}: {}{}",
                if ok { "OK" } else { "FAILED" },
                if bytes.is_empty() {
                    String::new()
                } else {
                    format!(" ({bytes})")
                }
            );
            for e in r["errors"].as_array().into_iter().flatten() {
                println!("  error: {}", e.as_str().unwrap_or(""));
            }
            for w in r["warnings"].as_array().into_iter().flatten() {
                println!("  warning: {}", w.as_str().unwrap_or(""));
            }
            for m in r["missing"].as_array().into_iter().flatten() {
                println!("  missing: {}", m.as_str().unwrap_or(""));
            }
        }
    }
    if all_ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Compute the tight bounding box around the head joint (vertices weighted
/// to `head_joint` or any face joint, falling back to full mesh bounds).
fn head_bounds(mesh: &Mesh<'_>, rig: &FaceRig<'_>, head_joint: usize) -> (Vec3, f32) {
    let mut face_joints = vec![head_joint];
    for s in 0..rig.face_joint_count() {
        if let Some((j, _)) = rig.face_joint(s) {
            face_joints.push(j);
        }
    }
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    let mut found = false;
    for i in 0..mesh.vertex_count {
        let on_head = mesh.joint_count() == 0
            || mesh
                .influences(i)
                .iter()
                .any(|&(j, w)| w > 0.1 && face_joints.contains(&j));
        if !on_head {
            continue;
        }
        let p = mesh.position(i);
        for (k, v) in [p.x, p.y, p.z].into_iter().enumerate() {
            lo[k] = lo[k].min(v);
            hi[k] = hi[k].max(v);
        }
        found = true;
    }
    if !found {
        let (c, r) = mesh.bounds().unwrap_or((rig.head_position(), 0.15));
        return (c, r.max(0.08));
    }
    let c = Vec3::new(
        (lo[0] + hi[0]) * 0.5,
        (lo[1] + hi[1]) * 0.5,
        (lo[2] + hi[2]) * 0.5,
    );
    let dx = (hi[0] - lo[0]) * 0.5;
    let dy = (hi[1] - lo[1]) * 0.5;
    let dz = (hi[2] - lo[2]) * 0.5;
    let r = (dx * dx + dy * dy + dz * dz).sqrt().max(0.06);
    (c, r)
}

/// Small front-facing preview plate for console profiles when the project
/// has no separate plate models yet.
fn preview_plate(cx: f32, cy: f32, cz: f32, hw: f32, hh: f32, tex: SpriteId) -> Vec<u8> {
    let data = MeshData {
        positions: vec![
            [cx - hw, cy - hh, cz],
            [cx + hw, cy - hh, cz],
            [cx + hw, cy + hh, cz],
            [cx - hw, cy + hh, cz],
        ],
        normals: vec![[0.0, 0.0, 1.0]; 4],
        colors: vec![[255, 255, 255, 255]; 4],
        uvs: vec![[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        texture: Some(tex.0),
        indices: vec![0, 1, 2, 0, 2, 3],
        ..MeshData::default()
    };
    data.encode().expect("preview plate encodes")
}

#[allow(clippy::too_many_arguments)]
fn shot(
    root: &Path,
    name: &str,
    exprs: &[(String, f32)],
    look: Option<(f32, f32)>,
    platform: Platform,
    size: Option<(u32, u32)>,
    out_arg: Option<&str>,
    sheet: bool,
    json_out: bool,
) -> ExitCode {
    let result = (|| -> Result<(), String> {
        let assets = root.join("assets");
        let manifest = Manifest::load(&assets.join("manifest.toml"))?;
        let file = {
            let p = Path::new(name);
            if p.extension().is_some() && p.exists() {
                p.to_path_buf()
            } else {
                scene_face::face_file(root, name)
            }
        };
        let stem = file
            .file_name()
            .and_then(|f| f.to_str())
            .and_then(|f| f.strip_suffix(".face.ron"))
            .unwrap_or(name)
            .to_string();
        let def = FaceDef::load(&file)?;
        let tfac = pipeline_face::bake(root, &manifest, platform, &def)?
            .ok_or_else(|| format!("face/{stem} is not baked for {}", platform.key()))?;
        let rig = FaceRig::parse(&tfac).map_err(|e| format!("baked TFAC invalid: {e}"))?;

        // Bake the face's model: prefer the platform's own variant
        // (`<name>_n64`, `<name>_3ds`) when the PC model does not bake there.
        let model_logical = def.model_path();
        let short = model_logical
            .strip_prefix("models/")
            .unwrap_or(&model_logical);
        let base_decl = manifest
            .models
            .get(short)
            .ok_or_else(|| format!("`{model_logical}` is not in the manifest"))?;
        let variant_name = format!("{short}_{}", platform.key());
        let (draw_short, decl, model_plat) = if base_decl.bakes_for(platform) {
            (short.to_string(), base_decl, platform)
        } else if let Some(v) = manifest
            .models
            .get(&variant_name)
            .filter(|v| v.bakes_for(platform))
        {
            (variant_name, v, platform)
        } else {
            (short.to_string(), base_decl, Platform::Pc)
        };
        let draw_logical = format!("models/{draw_short}");
        let src = resolve_source(&assets, model_plat, &decl.file)?;
        let mut opts = decl.options_for(model_plat, &draw_short);
        opts.grading = manifest.console_grading(&assets, model_plat, decl.grading.as_deref())?;
        opts.palette = manifest.palette_bake(&assets, model_plat, decl)?;
        let tmdl = bake_model(&src, &opts)?;
        let mesh = Mesh::from_tmdl(&tmdl).map_err(|e| format!("baked model invalid: {e:?}"))?;
        let head_name = def.head.as_deref().unwrap_or("head");
        let draw_head_joint = joint_names(&src, &opts)
            .ok()
            .and_then(|ns| ns.iter().position(|n| n == head_name))
            .unwrap_or_else(|| rig.head_joint());

        let profile = match platform {
            Platform::Pc => SimProfile::Native,
            Platform::Web => SimProfile::Web,
            Platform::N64 => SimProfile::N64,
            Platform::N3ds => SimProfile::N3ds,
        };
        let mut renderer = pollster::block_on(PcRenderer::new_headless(profile))
            .map_err(|e| format!("headless GPU unavailable: {e}"))?;
        let (tile_w, tile_h) = match (profile, size) {
            (SimProfile::Native | SimProfile::Web, Some((w, h))) => {
                renderer.set_internal_size(w, h);
                (w, h)
            }
            (SimProfile::Native | SimProfile::Web, None) => {
                let s = if sheet { (256, 256) } else { (512, 512) };
                renderer.set_internal_size(s.0, s.1);
                s
            }
            _ => renderer.internal_size(),
        };

        let model_id = ModelId::from_path(&draw_logical);
        renderer.upload_mesh(model_id, tmdl.clone());

        // Upload any texture baked on the model or referenced by cell drawings.
        let model_textures = decl
            .texture
            .as_deref()
            .into_iter()
            .chain(decl.textures.values().map(String::as_str));
        for sprite_logical in model_textures.chain(def.sprites()) {
            let Some(sp_short) = sprite_logical.strip_prefix("sprites/") else {
                continue;
            };
            let Some(sp_decl) = manifest.sprites.get(sp_short) else {
                continue;
            };
            let sp_src = resolve_source(&assets, model_plat, &sp_decl.file)?;
            let (w, h, rgba) = trino_asset_pipeline::decode_png(&sp_src)?;
            renderer.upload_sprite(SpriteId::from_path(sprite_logical), w, h, &rgba);
        }

        // Frame tightly on the head joint / head vertices.
        let (head_center, head_radius) = head_bounds(&mesh, &rig, draw_head_joint);
        let fov_y = 32.0f32.to_radians();
        let dist = (head_radius / (fov_y * 0.5).sin()) * 1.25;
        let cam = Camera3 {
            eye: Vec3::new(head_center.x, head_center.y, head_center.z + dist),
            target: head_center,
            fov_y,
            ..Camera3::DEFAULT
        };
        let light = Light {
            dir: Vec3::new(-0.25, -0.35, -0.9),
            ambient: 0.45,
            ..DEFAULT_LIGHT
        };

        // Console plates: use the character's real plate models when declared
        // (`<short>_face_eyes`, `<short>_face_mouth`), else synthetic preview plates.
        let real_plate = |part: &str| -> Result<Option<(ModelId, Vec<u8>)>, String> {
            let pname = format!("{short}_face_{part}");
            let Some(pdecl) = manifest
                .models
                .get(&pname)
                .filter(|d| d.bakes_for(platform))
            else {
                return Ok(None);
            };
            let psrc = resolve_source(&assets, platform, &pdecl.file)?;
            let mut popts = pdecl.options_for(platform, &pname);
            popts.grading =
                manifest.console_grading(&assets, platform, pdecl.grading.as_deref())?;
            popts.palette = manifest.palette_bake(&assets, platform, pdecl)?;
            let ptmdl = bake_model(&psrc, &popts)?;
            Ok(Some((
                ModelId::from_path(&format!("models/{pname}")),
                ptmdl,
            )))
        };
        let (eyes_plate, mouth_plate, real_plates) =
            match (real_plate("eyes")?, real_plate("mouth")?) {
                (Some((ei, em)), Some((mi, mm))) => {
                    renderer.upload_mesh(ei, em);
                    renderer.upload_mesh(mi, mm);
                    (ei, mi, true)
                }
                _ => {
                    let eyes_plate = ModelId::from_path("__face_shot_eyes");
                    let mouth_plate = ModelId::from_path("__face_shot_mouth");
                    let default_eye = rig
                        .eye_cell(ExprId::from_name("neutral"))
                        .unwrap_or(SpriteId(0));
                    let default_mouth = rig
                        .mouth_cell(ExprId::from_name("neutral"))
                        .unwrap_or(SpriteId(0));
                    let front_z = head_center.z + head_radius * 0.92;
                    renderer.upload_mesh(
                        eyes_plate,
                        preview_plate(
                            head_center.x,
                            head_center.y + head_radius * 0.14,
                            front_z,
                            head_radius * 0.48,
                            head_radius * 0.20,
                            default_eye,
                        ),
                    );
                    renderer.upload_mesh(
                        mouth_plate,
                        preview_plate(
                            head_center.x,
                            head_center.y - head_radius * 0.28,
                            front_z,
                            head_radius * 0.28,
                            head_radius * 0.13,
                            default_mouth,
                        ),
                    );
                    (eyes_plate, mouth_plate, false)
                }
            };

        let head_world = Mat34::IDENTITY.mul(&rig.head_rest());
        let tier = renderer.caps().face_tier;

        // Helper that renders one Face configuration into RGBA pixels.
        let mut render_one = |weights: &[(String, f32)], look_deg: Option<(f32, f32)>| -> Vec<u8> {
            let mut face = Face::new(1);
            face.life(false);
            for (ename, w) in weights {
                face.set(ExprId::from_name(ename), *w);
            }
            if let Some((yaw_deg, pitch_deg)) = look_deg {
                let yaw = yaw_deg.to_radians();
                let pitch = pitch_deg.to_radians();
                let dir = Quat::angle_axis(yaw, Vec3::new(0.0, 1.0, 0.0)).rotate(
                    Quat::angle_axis(-pitch, Vec3::new(1.0, 0.0, 0.0))
                        .rotate(Vec3::new(0.0, 0.0, 1.0)),
                );
                face.look_dir(dir);
                for _ in 0..30 {
                    face.update(&rig, &head_world, 1.0 / 30.0);
                }
            }
            renderer.begin_frame(Color::rgb(28, 32, 42));
            renderer.set_camera(&cam);
            renderer.set_light(&light);
            let anim = renderer.pose_face(model_id, None, &Mat34::IDENTITY, &rig, &face);
            renderer.draw_model_matrix(
                model_id,
                &Mat34::IDENTITY,
                Material::VertexLit,
                &ModelParams {
                    anim,
                    ..ModelParams::DEFAULT
                },
            );
            if tier == FaceTier::Cells {
                let plate_params = if real_plates {
                    ModelParams::DEFAULT
                } else {
                    ModelParams {
                        shading: Shading::Unlit,
                        double_sided: true,
                        ..ModelParams::DEFAULT
                    }
                };
                renderer.draw_face_cells(
                    eyes_plate,
                    mouth_plate,
                    &head_world,
                    &rig,
                    &face,
                    &plate_params,
                );
            }
            renderer.end_frame();
            renderer.read_offscreen()
        };

        let (out_w, out_h, out_rgba, labels) = if sheet {
            type TileSpec = (String, Vec<(String, f32)>, Option<(f32, f32)>);
            let mut list: Vec<TileSpec> = vec![("neutral".into(), Vec::new(), look)];
            if !def.poses.is_empty() && tier == FaceTier::Joints {
                for (ename, _) in &def.poses {
                    list.push((ename.clone(), vec![(ename.clone(), 1.0)], look));
                }
            } else {
                let mirror = if rig.flags() & trino_core::anim::face::MIRRORED != 0 {
                    -1.0
                } else {
                    1.0
                };
                let mut seen: Vec<String> = vec!["neutral".into()];
                for (ename, _) in def.eyes.iter().chain(&def.mouth) {
                    if !seen.contains(ename) {
                        seen.push(ename.clone());
                        if ename == "blink" {
                            list.push((
                                "blink".into(),
                                vec![("blink_l".into(), 1.0), ("blink_r".into(), 1.0)],
                                look,
                            ));
                        } else if ename == "look_l" {
                            list.push(("look_l".into(), Vec::new(), Some((25.0 * mirror, 0.0))));
                        } else if ename == "look_r" {
                            list.push(("look_r".into(), Vec::new(), Some((-25.0 * mirror, 0.0))));
                        } else if ename == "look_u" {
                            list.push(("look_u".into(), Vec::new(), Some((0.0, 18.0))));
                        } else if ename == "look_d" {
                            list.push(("look_d".into(), Vec::new(), Some((0.0, -18.0))));
                        } else {
                            list.push((ename.clone(), vec![(ename.clone(), 1.0)], look));
                        }
                    }
                }
            }
            let mut tiles: Vec<(String, Vec<u8>)> = Vec::with_capacity(list.len());
            for (label, w, l) in &list {
                let mut rgba = render_one(w, *l);
                stamp_label(&mut rgba, tile_w, tile_h, label);
                tiles.push((label.clone(), rgba));
            }
            let cols = tiles.len().clamp(1, 4) as u32;
            let rows = (tiles.len() as u32).div_ceil(cols);
            let grid_w = cols * tile_w;
            let grid_h = rows * tile_h;
            let mut grid = vec![0u8; (grid_w * grid_h * 4) as usize];
            for px in grid.as_chunks_mut::<4>().0 {
                px.copy_from_slice(&[20, 22, 28, 255]);
            }
            for (idx, (_, rgba)) in tiles.iter().enumerate() {
                let cx = (idx as u32 % cols) * tile_w;
                let cy = (idx as u32 / cols) * tile_h;
                let row_bytes = (tile_w * 4) as usize;
                for y in 0..tile_h {
                    let src_off = (y * tile_w * 4) as usize;
                    let dst_off = (((cy + y) * grid_w + cx) * 4) as usize;
                    grid[dst_off..dst_off + row_bytes]
                        .copy_from_slice(&rgba[src_off..src_off + row_bytes]);
                }
            }
            let labels: Vec<String> = tiles.into_iter().map(|(l, _)| l).collect();
            (grid_w, grid_h, grid, labels)
        } else {
            let rgba = render_one(exprs, look);
            (tile_w, tile_h, rgba, Vec::new())
        };

        let out = out_arg.map_or_else(
            || {
                let suffix = if sheet { "_sheet" } else { "" };
                root.join("target/face-shot")
                    .join(format!("{stem}_{}{suffix}.png", platform.key()))
            },
            |o| {
                let p = Path::new(o);
                if p.is_absolute() {
                    p.to_path_buf()
                } else {
                    root.join(p)
                }
            },
        );
        crate::ui_render::write_png(&out, out_w, out_h, &out_rgba)?;

        if json_out {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "ok": true,
                    "face": stem,
                    "model": model_logical,
                    "platform": platform.key(),
                    "tier": match tier {
                        FaceTier::Joints => "joints",
                        FaceTier::Cells => "cells",
                    },
                    "sheet": sheet,
                    "labels": labels,
                    "width": out_w,
                    "height": out_h,
                    "out": out.display().to_string(),
                }))
                .unwrap()
            );
        } else {
            println!(
                "wrote {} ({out_w}x{out_h}, {} on {})",
                out.display(),
                if sheet {
                    format!("{} expressions", labels.len())
                } else {
                    "1 view".to_string()
                },
                platform.key()
            );
        }
        Ok(())
    })();

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(&e, json_out),
    }
}

/// Stamp a crisp 5x7 ASCII label into the top-left corner of an RGBA tile.
fn stamp_label(rgba: &mut [u8], w: u32, h: u32, text: &str) {
    let scale = if w >= 240 { 2u32 } else { 1u32 };
    let bar_h = (9 * scale + 4).min(h);
    let bar_w = ((text.len() as u32 * 6 + 3) * scale).min(w);
    for y in 0..bar_h {
        for x in 0..bar_w {
            let off = ((y * w + x) * 4) as usize;
            rgba[off] = (rgba[off] as u16 / 3) as u8;
            rgba[off + 1] = (rgba[off + 1] as u16 / 3) as u8;
            rgba[off + 2] = (rgba[off + 2] as u16 / 3) as u8;
            rgba[off + 3] = 255;
        }
    }
    let mut cx = 2 * scale;
    let cy = 2 * scale;
    for ch in text.bytes() {
        if cx + 5 * scale > w {
            break;
        }
        let glyph = glyph_5x7(ch.to_ascii_uppercase());
        for (row, &bits) in glyph.iter().enumerate() {
            for col in 0..5u32 {
                if bits & (1 << (4 - col)) != 0 {
                    for sy in 0..scale {
                        for sx in 0..scale {
                            let x = cx + col * scale + sx;
                            let y = cy + row as u32 * scale + sy;
                            if x < w && y < h {
                                let off = ((y * w + x) * 4) as usize;
                                rgba[off..off + 4].copy_from_slice(&[245, 248, 255, 255]);
                            }
                        }
                    }
                }
            }
        }
        cx += 6 * scale;
    }
}

fn glyph_5x7(c: u8) -> [u8; 7] {
    match c {
        b'A' => [0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        b'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        b'C' => [0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E],
        b'D' => [0x1E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x1E],
        b'E' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F],
        b'F' => [0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10],
        b'G' => [0x0E, 0x11, 0x10, 0x13, 0x11, 0x11, 0x0F],
        b'H' => [0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11],
        b'I' => [0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E],
        b'J' => [0x07, 0x02, 0x02, 0x02, 0x12, 0x12, 0x0C],
        b'K' => [0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11],
        b'L' => [0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F],
        b'M' => [0x11, 0x1B, 0x15, 0x11, 0x11, 0x11, 0x11],
        b'N' => [0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11],
        b'O' => [0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        b'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        b'Q' => [0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D],
        b'R' => [0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11],
        b'S' => [0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E],
        b'T' => [0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04],
        b'U' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E],
        b'V' => [0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04],
        b'W' => [0x11, 0x11, 0x11, 0x11, 0x15, 0x1B, 0x11],
        b'X' => [0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11],
        b'Y' => [0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04],
        b'Z' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F],
        b'0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        b'1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        b'2' => [0x0E, 0x11, 0x01, 0x06, 0x08, 0x10, 0x1F],
        b'3' => [0x0E, 0x11, 0x01, 0x06, 0x01, 0x11, 0x0E],
        b'4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        b'5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        b'6' => [0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E],
        b'7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        b'8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        b'9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C],
        b'_' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F],
        b'-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        _ => [0x00; 7],
    }
}
