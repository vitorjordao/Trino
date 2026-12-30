//! `cargo xtask anim fit`: a clip of one standard humanoid on another's
//! proportions (issue #395). `trino_asset_pipeline::humanoid_fit` solves it;
//! here it is written into a `.glb` beside everything the destination file
//! had, and measured as `model inspect --anim` measures any clip.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use trino_asset_pipeline::anim::{ClipMetrics, Limits, clip_metrics, stance_drift};
use trino_asset_pipeline::humanoid_fit::{Fitted, fit};
use trino_asset_pipeline::model::{JointNode, load_mesh_with};
use trino_asset_pipeline::{Manifest, ModelOptions, Platform, bake_model, gltf_buffers};

/// What a planted foot may slide in a frame (meters): the clip still reads as
/// standing on the ground.
const SLIDE: f32 = 0.01;

/// One side's clip, measured on its own model.
struct Measured {
    metrics: ClipMetrics,
    drift: f32,
}

pub struct Report {
    clip: String,
    from: PathBuf,
    to: PathBuf,
    out: PathBuf,
    fps: f32,
    fitted: Fitted,
    source: Measured,
    result: Measured,
    warnings: Vec<String>,
}

pub fn run(
    root: &Path,
    manifest: &Manifest,
    clip: &str,
    from: &str,
    to: &str,
    out: Option<PathBuf>,
    fps: f32,
) -> Result<Report, String> {
    let (from, from_opts) = model(root, manifest, from, fps)?;
    let (to, to_opts) = model(root, manifest, to, fps)?;
    let out = out.unwrap_or_else(|| {
        let stem = to.file_stem().unwrap_or_default().to_string_lossy();
        root.join("target/anim-fit")
            .join(format!("{stem}-{clip}.glb"))
    });
    if out
        .extension()
        .is_none_or(|e| !e.eq_ignore_ascii_case("glb"))
    {
        return Err(format!("--out writes a .glb, not {}", out.display()));
    }
    let data = load_mesh_with(&to, &to_opts)?;
    let fitted = fit(&load_mesh_with(&from, &from_opts)?, &data, clip)?;
    let glb = with_clip(&to, &data.joint_nodes, &fitted)?;
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&out, glb).map_err(|e| format!("{}: {e}", out.display()))?;

    // Both as the engine plays them, the result from the file just written.
    let source = measure(&from, &from_opts, clip)?;
    let result = measure(&out, &to_opts, clip)?;
    let mut warnings = fitted.warnings.clone();
    if result.metrics.foot_slide > SLIDE {
        warnings.push(format!(
            "a planted foot slides {:.1} cm in one frame (the source's: {:.1} cm)",
            result.metrics.foot_slide * 100.0,
            source.metrics.foot_slide * 100.0
        ));
    }
    // The slide has its own line above.
    warnings.extend(
        result
            .metrics
            .warnings
            .iter()
            .filter(|w| !w.contains("slides"))
            .cloned(),
    );
    Ok(Report {
        clip: clip.to_string(),
        from,
        to,
        out,
        fps,
        fitted,
        source,
        result,
        warnings,
    })
}

fn measure(path: &Path, opts: &ModelOptions, clip: &str) -> Result<Measured, String> {
    let tmdl = bake_model(path, opts)?;
    Ok(Measured {
        metrics: clip_metrics(&tmdl, clip, Limits::default())?,
        drift: stance_drift(&tmdl, clip)?,
    })
}

/// `models/<name>` (the PC's master and the manifest's options) or a file.
/// Neither mirrored nor with its root motion taken out: the clip is written
/// in the file's own space.
fn model(
    root: &Path,
    manifest: &Manifest,
    name: &str,
    fps: f32,
) -> Result<(PathBuf, ModelOptions), String> {
    let declared = name
        .strip_prefix("models/")
        .and_then(|short| manifest.models.get(short));
    let (path, opts) = match declared {
        Some(decl) => {
            let assets = root.join("assets");
            let path = trino_asset_pipeline::resolve_source(&assets, Platform::Pc, &decl.file)
                .map_err(|e| format!("{name}: {e}"))?;
            let own = decl.options();
            let opts = ModelOptions {
                smooth: own.smooth,
                weights: own.weights,
                once: own.once,
                ..ModelOptions::default()
            };
            (path, opts)
        }
        None => {
            let path = PathBuf::from(name);
            if !path.is_file() {
                return Err(format!(
                    "{name}: neither a model of the manifest nor a file"
                ));
            }
            let opts = ModelOptions {
                smooth: true,
                ..ModelOptions::default()
            };
            (path, opts)
        }
    };
    Ok((
        path,
        ModelOptions {
            anim_fps: fps,
            ..opts
        },
    ))
}

/// The file at `path` as a `.glb` with the fitted clip in it (in the place of
/// one of that name): one buffer, the pictures that were beside it inside.
fn with_clip(path: &Path, nodes: &[JointNode], fitted: &Fitted) -> Result<Vec<u8>, String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let bytes = std::fs::read(path).map_err(|e| err(&e))?;
    let text = if bytes.starts_with(b"glTF") {
        let size = bytes
            .get(12..16)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize);
        size.and_then(|n| bytes.get(20..20usize.checked_add(n)?))
            .ok_or_else(|| err(&"a .glb cut short"))?
    } else {
        &bytes[..]
    };
    let mut doc: Value = serde_json::from_slice(text).map_err(|e| err(&e))?;

    let mut bin: Vec<u8> = Vec::new();
    let mut starts = Vec::new();
    for b in gltf_buffers(path)? {
        starts.push(append(&mut bin, &b));
    }
    for v in list(&mut doc, "bufferViews") {
        let of = v["buffer"].as_u64().unwrap_or(0) as usize;
        let start = starts.get(of).copied().unwrap_or(0);
        v["byteOffset"] = json!(v["byteOffset"].as_u64().unwrap_or(0) as usize + start);
        v["buffer"] = json!(0);
    }
    for i in 0..doc["images"].as_array().map_or(0, Vec::len) {
        let Some(uri) = doc["images"][i]["uri"].as_str().map(str::to_string) else {
            continue;
        };
        if uri.starts_with("data:") {
            continue;
        }
        let file = path.with_file_name(uri.replace("%20", " "));
        let picture = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let kind = if picture.starts_with(&[0xFF, 0xD8]) {
            "image/jpeg"
        } else {
            "image/png"
        };
        let view = add_view(&mut doc, &mut bin, &picture);
        if let Some(image) = doc["images"][i].as_object_mut() {
            image.remove("uri");
            image.insert("bufferView".into(), json!(view));
            image.insert("mimeType".into(), json!(kind));
        }
    }

    let clip = &fitted.clip;
    let count = clip.frames.len();
    let times: Vec<f32> = (0..count).map(|f| f as f32 / clip.fps).collect();
    let end = times.last().copied().unwrap_or(0.0);
    let times = add_floats(&mut doc, &mut bin, &times, 1);
    doc["accessors"][times]["min"] = json!([0.0]);
    doc["accessors"][times]["max"] = json!([end]);
    let (mut channels, mut samplers) = (Vec::new(), Vec::new());
    let mut channel = |node: usize, path: &str, output: usize| {
        channels.push(json!({
            "sampler": samplers.len(), "target": { "node": node, "path": path }
        }));
        samplers.push(json!({
            "input": times, "output": output, "interpolation": "LINEAR"
        }));
    };
    for (j, node) in nodes.iter().enumerate() {
        if !fitted.driven.get(j).copied().unwrap_or(false) {
            continue;
        }
        let own: Vec<_> = clip.frames.iter().map(|f| node.own(&f[j])).collect();
        let mut turns: Vec<[f32; 4]> = own.iter().map(|t| t.r).collect();
        for f in 1..count {
            let (a, b) = (turns[f - 1], turns[f]);
            if a.iter().zip(&b).map(|(x, y)| x * y).sum::<f32>() < 0.0 {
                turns[f] = b.map(|v| -v);
            }
        }
        let at = add_floats(&mut doc, &mut bin, turns.as_flattened(), 4);
        channel(node.node, "rotation", at);
        if j == fitted.hips {
            let way: Vec<[f32; 3]> = own.iter().map(|t| t.t).collect();
            let at = add_floats(&mut doc, &mut bin, way.as_flattened(), 3);
            channel(node.node, "translation", at);
        }
    }
    let clips = list(&mut doc, "animations");
    clips.retain(|a| a["name"].as_str() != Some(&clip.name));
    clips.push(json!({ "name": clip.name, "channels": channels, "samplers": samplers }));

    append(&mut bin, &[]);
    doc["buffers"] = json!([{ "byteLength": bin.len() }]);
    let mut text = serde_json::to_vec(&doc).map_err(|e| err(&e))?;
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let mut out = Vec::with_capacity(28 + text.len() + bin.len());
    out.extend(b"glTF");
    for n in [2, 28 + text.len() + bin.len(), text.len()] {
        out.extend((n as u32).to_le_bytes());
    }
    out.extend(b"JSON");
    out.extend(&text);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(b"BIN\0");
    out.extend(&bin);
    Ok(out)
}

/// The document's list `key`, made when it has none.
fn list<'a>(doc: &'a mut Value, key: &str) -> &'a mut Vec<Value> {
    if !doc[key].is_array() {
        doc[key] = json!([]);
    }
    doc[key].as_array_mut().expect("just made")
}

/// Put `bytes` at the next multiple of four; where that is.
fn append(bin: &mut Vec<u8>, bytes: &[u8]) -> usize {
    bin.resize(bin.len().next_multiple_of(4), 0);
    let at = bin.len();
    bin.extend(bytes);
    at
}

fn add_view(doc: &mut Value, bin: &mut Vec<u8>, bytes: &[u8]) -> usize {
    let at = append(bin, bytes);
    let views = list(doc, "bufferViews");
    views.push(json!({ "buffer": 0, "byteOffset": at, "byteLength": bytes.len() }));
    views.len() - 1
}

/// An accessor of `n` floats an element.
fn add_floats(doc: &mut Value, bin: &mut Vec<u8>, vals: &[f32], n: usize) -> usize {
    let bytes: Vec<u8> = vals.iter().flat_map(|v| v.to_le_bytes()).collect();
    let view = add_view(doc, bin, &bytes);
    let accessors = list(doc, "accessors");
    accessors.push(json!({
        "bufferView": view, "componentType": 5126, "count": vals.len() / n,
        "type": (["", "SCALAR", "VEC2", "VEC3", "VEC4"][n])
    }));
    accessors.len() - 1
}

impl Report {
    pub fn json(&self) -> String {
        let side = |path: &Path, m: &Measured| {
            json!({
                "file": path.display().to_string(),
                "speed": m.metrics.speed,
                "foot_slide": m.metrics.foot_slide,
                "stance_drift": m.drift,
                "lowest": m.metrics.lowest,
            })
        };
        json!({
            "ok": true,
            "clip": self.clip,
            "to": self.to.display().to_string(),
            "from": side(&self.from, &self.source),
            "out": side(&self.out, &self.result),
            "frames": self.fitted.clip.frames.len(),
            "fps": self.fps,
            "leg_scale": self.fitted.leg_scale,
            "hips_sink": self.fitted.sink,
            "warnings": self.warnings,
        })
        .to_string()
    }

    pub fn text(&self) -> String {
        let side = |m: &Measured| {
            format!(
                "stride {:.2} m/s, foot slide {:.2} cm in one frame, {:.2} cm over a whole step, \
                 lowest y {:.3}",
                m.metrics.speed,
                m.metrics.foot_slide * 100.0,
                m.drift * 100.0,
                m.metrics.lowest
            )
        };
        let mut s = format!(
            "clip `{}`: {} frames at {} fps, legs x{:.3}, hips {:.1} cm lower\n",
            self.clip,
            self.fitted.clip.frames.len(),
            self.fps,
            self.fitted.leg_scale,
            self.fitted.sink * 100.0
        );
        s += &format!("  from {}: {}\n", self.from.display(), side(&self.source));
        s += &format!("  to   {}: {}\n", self.to.display(), side(&self.result));
        for w in &self.warnings {
            s += &format!("  warning: {w}\n");
        }
        s += &format!("  wrote {}\n", self.out.display());
        s
    }
}
