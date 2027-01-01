//! `cargo xtask texture inspect <sprites/x|fonts/x> [--platform pc|n64|3ds|web]
//! [--json]` — what each platform keeps of a texture: its format and why
//! (`auto`'s weighing, with every candidate it measured), bytes, PSNR
//! against the master and its share of the platform's texture memory
//! (`trino_asset_pipeline::texture::inspect`).
//!
//! `cargo xtask texture report [--platform ..] [--json]` — every sprite and
//! font atlas of the project, biggest first, with each platform's totals
//! against RGBA8. A texture whose bake would fail (a declared format below
//! its `min_psnr`) is listed with the error and fails the command.
//!
//! `cargo xtask texture normal-from-height <height.png> --span-mm N --tile-m M
//! --out x.png` — a normal map (glTF's, green up) from a height field;
//! `texture pack-orm --occlusion a.png --roughness 0.8 --metal m.png --out
//! x.png` — the three in one picture, each a file or a number
//! (`trino_asset_pipeline::texture::make`, issue #365).
//!
//! On the 3DS the PSNR comes from the pipeline's own encoder (what the PC's
//! 3DS profile draws). With devkitPro installed and a power-of-two master,
//! `inspect` decodes the real `tex3ds` output too (`psnr_tex3ds`).
//!
//! On the Web the bytes are the download (the `.ktx2` file, or RGBA8) and
//! the memory is its VRAM once a browser transcodes it; the PSNR is of
//! Binomial's own decode (the transcoder the browser runs).

use std::path::Path;
use std::process::{Command, ExitCode};

use trino_asset_pipeline::texture::{
    self, Candidate, N3dsFormat, TextureReport, angle_text, db, kept, make,
};
use trino_asset_pipeline::{Manifest, Platform, texel};

const USAGE: &str = "xtask: usage:
  cargo xtask texture inspect <sprites/x|fonts/x> [--platform pc|n64|3ds|web] [--json]
  cargo xtask texture report [--platform pc|n64|3ds|web] [--json]
  cargo xtask texture normal-from-height <height.png> --span-mm <n> --tile-m <n> --out <x.png> [--clamp] [--json]
  cargo xtask texture pack-orm [--occlusion <png|0..1>] [--roughness <png|0..1> | --smoothness <png|0..1>] [--metal <png|0..1>] --out <x.png> [--json]";

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    let (cmd, rest) = match args {
        ["inspect", logical, rest @ ..] => (Some(*logical), rest),
        ["report", rest @ ..] => (None, rest),
        ["normal-from-height", height, rest @ ..] => {
            return done(normal_from_height(root, height, rest));
        }
        ["pack-orm", rest @ ..] => return done(pack_orm(root, rest)),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::FAILURE;
        }
    };
    let Some((platforms, json)) = options(rest) else {
        return ExitCode::FAILURE;
    };
    match cmd {
        Some(logical) => inspect(root, logical, &platforms, json),
        None => report(root, &platforms, json),
    }
}

/// A command that writes a picture: what it says, or why it can't.
fn done(r: Result<String, String>) -> ExitCode {
    match r {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// `--key value` pairs and bare flags, each once, none unknown.
fn pairs<'a>(
    rest: &[&'a str],
    keys: &[&str],
    flags: &[&str],
) -> Result<std::collections::BTreeMap<&'a str, &'a str>, String> {
    let mut out = std::collections::BTreeMap::new();
    let mut it = rest.iter();
    while let Some(&a) = it.next() {
        let value = if flags.contains(&a) {
            ""
        } else if keys.contains(&a) {
            it.next().ok_or_else(|| format!("{a} needs a value"))?
        } else {
            return Err(format!("unknown argument `{a}`\n{USAGE}"));
        };
        if out.insert(a, value).is_some() {
            return Err(format!("{a} is given twice"));
        }
    }
    Ok(out)
}

/// Write a made picture, and say so as text or as JSON.
fn write_made(
    root: &Path,
    out: &str,
    (w, h, rgba): (u32, u32, &[u8]),
    json: bool,
    about: serde_json::Value,
    text: &str,
) -> Result<String, String> {
    let path = root.join(out);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let png = trino_asset_pipeline::font::encode_png(w, h, rgba)?;
    std::fs::write(&path, png).map_err(|e| format!("{}: {e}", path.display()))?;
    if !json {
        return Ok(format!("wrote {out} ({w}x{h}): {text}"));
    }
    let mut doc = serde_json::json!({ "out": out, "width": w, "height": h });
    for (k, v) in about.as_object().into_iter().flatten() {
        doc[k] = v.clone();
    }
    serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())
}

fn normal_from_height(root: &Path, height: &str, rest: &[&str]) -> Result<String, String> {
    let args = pairs(
        rest,
        &["--span-mm", "--tile-m", "--out"],
        &["--clamp", "--json"],
    )?;
    let number = |key: &str, what: &str| -> Result<f32, String> {
        let v = args
            .get(key)
            .ok_or_else(|| format!("{key} is missing: {what}"))?;
        match v.parse::<f32>() {
            Ok(n) if n.is_finite() && n > 0.0 => Ok(n),
            _ => Err(format!("{key} {v}: a number over 0 ({what})")),
        }
    };
    let span = number("--span-mm", "how high white is over black, in millimetres")?;
    let tile = number("--tile-m", "how many metres the picture is wide")?;
    let out = args
        .get("--out")
        .ok_or("--out is missing: the PNG to write")?;
    let clamp = args.contains_key("--clamp");
    let h = make::Gray::load(&root.join(height))?;
    let rgba = make::normal_from_height(&h, span / 1000.0, tile, !clamp);
    let steep = make::steepest(&rgba);
    write_made(
        root,
        out,
        (h.width, h.height, &rgba),
        args.contains_key("--json"),
        serde_json::json!({
            "span_mm": span, "tile_m": tile, "bits": h.bits, "steepest_degrees": steep,
        }),
        &format!(
            "{span} mm over {tile} m, steepest {steep:.1} degrees, from {} bits; \
             declare it with kind = \"normal\"",
            h.bits
        ),
    )
}

fn pack_orm(root: &Path, rest: &[&str]) -> Result<String, String> {
    let args = pairs(
        rest,
        &[
            "--occlusion",
            "--roughness",
            "--smoothness",
            "--metal",
            "--out",
        ],
        &["--json"],
    )?;
    let out = args
        .get("--out")
        .ok_or("--out is missing: the PNG to write")?;
    let source = |key: &str| -> Result<Option<make::Channel>, String> {
        let Some(v) = args.get(key) else {
            return Ok(None);
        };
        match v.parse::<f32>() {
            Ok(n) if (0.0..=1.0).contains(&n) => Ok(Some(make::Channel::Level(n))),
            Ok(_) => Err(format!("{key} {v}: a number is 0 to 1")),
            Err(_) => make::Gray::load(&root.join(v)).map(|g| Some(make::Channel::Map(g))),
        }
    };
    let rough = match (source("--roughness")?, source("--smoothness")?) {
        (Some(_), Some(_)) => {
            return Err("--roughness or --smoothness, not both".into());
        }
        (None, Some(s)) => Some(s.inverted()),
        (r, None) => r,
    };
    let (w, h, rgba) = make::pack_orm(source("--occlusion")?, rough, source("--metal")?)?;
    write_made(
        root,
        out,
        (w, h, &rgba),
        args.contains_key("--json"),
        serde_json::json!({}),
        "red occlusion, green roughness, blue metalness; declare it with kind = \"orm\"",
    )
}

/// `--platform` and `--json`.
fn options(rest: &[&str]) -> Option<(Vec<Platform>, bool)> {
    let mut platforms = Platform::ALL.to_vec();
    let mut json = false;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        match *a {
            "--json" => json = true,
            "--platform" => match it.next().and_then(|p| Platform::parse(p)) {
                Some(p) => platforms = vec![p],
                None => {
                    eprintln!("xtask: --platform needs pc, n64, 3ds or web");
                    return None;
                }
            },
            other => {
                eprintln!("xtask: unknown argument `{other}`\n{USAGE}");
                return None;
            }
        }
    }
    Some((platforms, json))
}

fn inspect(root: &Path, logical: &str, platforms: &[Platform], json: bool) -> ExitCode {
    let assets = root.join("assets");
    let reports = match texture::inspect(&assets, logical, platforms) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    for w in reports
        .first()
        .map(TextureReport::warnings)
        .unwrap_or_default()
    {
        eprintln!("warning: {logical}: {w}");
    }
    let measured: Vec<Option<f64>> = reports
        .iter()
        .map(|r| {
            (r.platform == Platform::N3ds)
                .then(|| tex3ds_psnr(&assets, logical, r))
                .flatten()
        })
        .collect();
    if json {
        let list: Vec<serde_json::Value> = reports
            .iter()
            .zip(&measured)
            .map(|(r, m)| to_json(r, *m))
            .collect();
        let doc = serde_json::json!({ "texture": logical, "platforms": list });
        println!("{}", serde_json::to_string_pretty(&doc).unwrap());
    } else {
        println!("{logical}");
        for (r, m) in reports.iter().zip(&measured) {
            let share = match r.share_percent() {
                Some(p) if p < 0.1 => {
                    format!("{p:.3}% of {} ({} B)", r.memory, r.memory_budget.unwrap())
                }
                Some(p) => format!("{p:.1}% of {} ({} B)", r.memory, r.memory_budget.unwrap()),
                None => format!("{} (no budget)", r.memory),
            };
            let mut keeps = match r.angle {
                Some(a) => format!("angle {}, PSNR {}", angle_text(a), db(r.psnr)),
                None => format!("PSNR {}", db(r.psnr)),
            };
            if let Some(m) = m {
                keeps.push_str(&format!(" (tex3ds {})", db(Some(*m))));
            }
            let levels = match r.levels {
                1 => String::new(),
                n => format!(" in {n} levels"),
            };
            println!(
                "  {:<4} {:<8} {}x{}  {:>8} B{levels}  {keeps}  {share}",
                r.platform.key(),
                r.format,
                r.width,
                r.height,
                r.bytes
            );
            println!("       why: {}", r.reason);
            if let Some(n) = &r.note {
                println!("       note: {n}");
            }
            if !r.candidates.is_empty() {
                let list: Vec<String> = r
                    .candidates
                    .iter()
                    .map(|c| {
                        format!(
                            "{} {} B {}",
                            c.format,
                            c.bytes,
                            kept(c.psnr, c.angle, r.kind)
                        )
                    })
                    .collect();
                println!("       measured: {}", list.join(" | "));
            }
        }
    }
    ExitCode::SUCCESS
}

/// The PC's figures are of BC blocks, which not every GPU holds.
const WITHOUT_BC: &str =
    "pc memory is of BC blocks: a GPU without BC (or TRINO_BC=0) holds them decoded to RGBA8";

fn holds_bc(entries: &[texture::TextureEntry]) -> bool {
    entries.iter().any(|e| {
        e.platforms.iter().any(|(p, r)| {
            *p == Platform::Pc && r.as_ref().is_ok_and(|r| r.format.starts_with("BC"))
        })
    })
}

/// The bytes a texture would take with RGBA8, its mipmaps too (the 3DS
/// pads), for the report's savings; none on the N64 (no RGBA8 there).
fn rgba8_bytes(r: &TextureReport) -> Option<u64> {
    match r.platform {
        Platform::Pc | Platform::Web => Some(r.rgba8_bytes()),
        Platform::N3ds => Some(N3dsFormat::Rgba8.texture_bytes(r.width, r.height)),
        Platform::N64 => None,
    }
}

fn report(root: &Path, platforms: &[Platform], json: bool) -> ExitCode {
    let entries = match texture::report_project(&root.join("assets"), platforms) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let size = |e: &texture::TextureEntry| {
        e.platforms
            .iter()
            .filter_map(|(_, r)| r.as_ref().ok().map(|r| r.memory_bytes))
            .max()
            .unwrap_or(0)
    };
    let mut entries = entries;
    entries.sort_by(|a, b| size(b).cmp(&size(a)).then(a.logical.cmp(&b.logical)));
    // `[art]` (issue #363): the largest textures and the budget.
    let manifest = Manifest::load(&root.join("assets/manifest.toml"));
    let art = manifest
        .ok()
        .filter(|m| m.art.is_some())
        .map(|m| texel::art_report(root, &m, platforms, &entries));
    let over_budget = art
        .as_ref()
        .is_some_and(|a| a.totals.iter().any(texel::Total::over));
    let failed = over_budget
        || entries
            .iter()
            .any(|e| e.platforms.iter().any(|(_, r)| r.is_err()));
    // Per-platform totals: bytes, bytes as RGBA8, textures `auto` picked.
    let totals: Vec<serde_json::Value> = platforms
        .iter()
        .map(|&p| {
            let reports = || {
                entries
                    .iter()
                    .flat_map(|e| &e.platforms)
                    .filter(move |(q, _)| *q == p)
                    .filter_map(|(_, r)| r.as_ref().ok())
            };
            let bytes: u64 = reports().map(|r| r.bytes).sum();
            let rgba8: Option<u64> = reports().map(rgba8_bytes).sum();
            let mut formats = std::collections::BTreeMap::<&str, u32>::new();
            // What each kind of texture weighs: its count and its bytes in
            // memory (on the Web, `bytes` is the download).
            let mut kinds = std::collections::BTreeMap::<&str, (u32, u64)>::new();
            for r in reports() {
                *formats.entry(r.format.as_str()).or_default() += 1;
                let kind = kinds.entry(r.kind.name()).or_default();
                kind.0 += 1;
                kind.1 += match p {
                    Platform::Web => r.memory_bytes,
                    _ => r.bytes,
                };
            }
            let kinds: serde_json::Map<String, serde_json::Value> = kinds
                .into_iter()
                .map(|(k, (n, bytes))| {
                    let v = serde_json::json!({ "textures": n, "memory_bytes": bytes });
                    (k.to_string(), v)
                })
                .collect();
            serde_json::json!({
                "platform": p.key(),
                "bytes": bytes,
                "rgba8_bytes": rgba8,
                // (The N64 holds one texture at a time in TMEM: no total.)
                "memory_bytes": (p != Platform::N64).then(|| texture::memory_total(&entries, p)),
                "auto": reports().filter(|r| r.auto).count(),
                "formats": formats,
                "kinds": kinds,
            })
        })
        .collect();
    if json {
        let list: Vec<serde_json::Value> = entries
            .iter()
            .map(|e| {
                let per: Vec<serde_json::Value> = e
                    .platforms
                    .iter()
                    .map(|(p, r)| match r {
                        Ok(r) => to_json(r, None),
                        Err(err) => serde_json::json!({ "platform": p.key(), "error": err }),
                    })
                    .collect();
                serde_json::json!({ "texture": e.logical, "platforms": per })
            })
            .collect();
        let mut doc = serde_json::json!({ "textures": list, "totals": totals });
        if let Some(a) = &art {
            doc["art"] = art_json(a);
        }
        if holds_bc(&entries) {
            doc["note"] = WITHOUT_BC.into();
        }
        println!("{}", serde_json::to_string_pretty(&doc).unwrap());
    } else {
        println!(
            "{} textures, biggest first (in memory, mips included)",
            entries.len()
        );
        for e in &entries {
            let cells: Vec<String> = e
                .platforms
                .iter()
                .map(|(p, r)| match r {
                    Ok(r) => format!(
                        "{} {}{} {} B {}{}",
                        p.key(),
                        r.format,
                        if r.auto { "*" } else { "" },
                        r.bytes,
                        kept(r.psnr, r.angle, r.kind),
                        chain(r)
                    ),
                    Err(_) => format!("{} FAILS", p.key()),
                })
                .collect();
            println!("  {:<32} {}", e.logical, cells.join("  |  "));
            for (_, r) in &e.platforms {
                if let Err(err) = r {
                    println!("      error: {err}");
                }
            }
        }
        println!("  (* = picked by auto)");
        for t in &totals {
            let rgba8 = t["rgba8_bytes"]
                .as_u64()
                .map_or(String::new(), |b| format!(" (RGBA8: {b} B)"));
            let memory = t["memory_bytes"]
                .as_u64()
                .map_or(String::new(), |b| format!(", {b} B in memory with mips"));
            println!(
                "  total {:<4} {} B{rgba8}{memory}, {} by auto: {}",
                t["platform"].as_str().unwrap(),
                t["bytes"],
                t["auto"],
                t["formats"]
            );
            let kinds = t["kinds"].as_object().expect("an object");
            if kinds.keys().any(|k| k != "color") {
                let list: Vec<String> = kinds
                    .iter()
                    .map(|(k, v)| format!("{k} {} ({} B)", v["textures"], v["memory_bytes"]))
                    .collect();
                println!("             in memory by kind: {}", list.join(", "));
            }
        }
        if holds_bc(&entries) {
            println!("  {WITHOUT_BC}");
        }
        if let Some(a) = &art {
            print_art(a);
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// ` (10920 B, 5 mips)` for a sprite with a chain.
fn chain(r: &TextureReport) -> String {
    if r.levels > 1 {
        format!(" ({} B, {} mips)", r.memory_bytes, r.levels)
    } else {
        String::new()
    }
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0)
}

fn print_art(a: &texel::ArtReport) {
    for o in &a.over_max {
        println!(
            "  over max_texture: {} {} is {}x{}, the limit is {}",
            o.platform.key(),
            o.texture,
            o.size.0,
            o.size.1,
            o.limit
        );
    }
    for u in &a.unseen {
        println!(
            "  larger than seen: {} {} {}x{}: no camera of the scenes samples its top mip \
             ({:.2} px per texel at most); {}x{} would do",
            u.platform.key(),
            u.texture,
            u.size.0,
            u.size.1,
            u.px_per_texel,
            u.enough.0,
            u.enough.1
        );
    }
    for t in &a.totals {
        println!(
            "  budget {:<4} {:<32} {:.2} of {:.0} MiB{}",
            t.platform.key(),
            t.name,
            mib(t.bytes),
            mib(t.budget),
            if t.over() { "  OVER" } else { "" }
        );
    }
}

fn art_json(a: &texel::ArtReport) -> serde_json::Value {
    let over: Vec<serde_json::Value> = a
        .over_max
        .iter()
        .map(|o| {
            serde_json::json!({
                "platform": o.platform.key(),
                "texture": o.texture,
                "width": o.size.0,
                "height": o.size.1,
                "max_texture": o.limit,
            })
        })
        .collect();
    let unseen: Vec<serde_json::Value> = a
        .unseen
        .iter()
        .map(|u| {
            serde_json::json!({
                "platform": u.platform.key(),
                "texture": u.texture,
                "width": u.size.0,
                "height": u.size.1,
                "px_per_texel": u.px_per_texel,
                "enough_width": u.enough.0,
                "enough_height": u.enough.1,
            })
        })
        .collect();
    let totals: Vec<serde_json::Value> = a
        .totals
        .iter()
        .map(|t| {
            serde_json::json!({
                "platform": t.platform.key(),
                "name": t.name,
                "bytes": t.bytes,
                "budget": t.budget,
                "over": t.over(),
            })
        })
        .collect();
    serde_json::json!({
        "over_max_texture": over,
        "larger_than_seen": unseen,
        "budgets": totals,
    })
}

fn candidate_json(c: &Candidate) -> serde_json::Value {
    serde_json::json!({
        "format": c.format,
        "bytes": c.bytes,
        "psnr": c.psnr.filter(|v| v.is_finite()),
        "lossless": c.psnr.is_some_and(f64::is_infinite),
        "fits": c.fits,
        "angle_mean": c.angle.map(|a| a.mean),
        "angle_p99": c.angle.map(|a| a.p99),
        "note": c.note,
    })
}

/// JSON numbers can't be infinite: lossless is `"psnr": null, "lossless": true`.
fn to_json(r: &TextureReport, tex3ds: Option<f64>) -> serde_json::Value {
    let finite = |v: Option<f64>| v.filter(|v| v.is_finite());
    let out = serde_json::json!({
        "platform": r.platform.key(),
        "format": r.format,
        "width": r.width,
        "height": r.height,
        "bytes": r.bytes,
        "levels": r.levels,
        "kind": r.kind.name(),
        "angle_mean": r.angle.map(|a| a.mean),
        "angle_p99": r.angle.map(|a| a.p99),
        "max_angle_mean": r.max_angle.map(|a| a.mean),
        "max_angle_p99": r.max_angle.map(|a| a.p99),
        "unit_length": r.normal.and_then(|n| n.unit_length),
        "looks_flipped": r.normal.and_then(|n| n.flipped),
        "warnings": r.warnings(),
        "psnr": finite(r.psnr),
        "lossless": r.psnr.is_some_and(f64::is_infinite),
        "psnr_tex3ds": finite(tex3ds),
        "memory": if r.memory.is_empty() { None } else { Some(r.memory) },
        "memory_bytes": r.memory_bytes,
        "memory_budget": r.memory_budget,
        "memory_percent": r.share_percent(),
        "note": r.note,
        "auto": r.auto,
        "reason": r.reason,
        "threshold": r.threshold,
        "content": r.content,
        "candidates": r.candidates.iter().map(candidate_json).collect::<Vec<_>>(),
    });
    out
}

/// PSNR of the real `tex3ds` output, when devkitPro is installed and the
/// master is a sprite with power-of-two sides (raw output is unpadded).
fn tex3ds_psnr(assets: &Path, logical: &str, r: &TextureReport) -> Option<f64> {
    let format = N3dsFormat::parse(&r.format)?;
    let pow2 = |n: u32| n >= 8 && n.is_power_of_two();
    if !pow2(r.width) || !pow2(r.height) {
        return None;
    }
    let name = logical.strip_prefix("sprites/")?;
    let tex3ds = crate::n3ds::tex3ds_tool().ok()?;
    let manifest = Manifest::load(&assets.join("manifest.toml")).ok()?;
    let source = trino_asset_pipeline::resolve_source(
        assets,
        Platform::N3ds,
        &manifest.sprites.get(name)?.file,
    )
    .ok()?;
    let dir = assets.join("../target/texture-inspect");
    std::fs::create_dir_all(&dir).ok()?;
    let out = dir.join(format!("{name}.{}.raw", format.tex3ds()));
    let ok = Command::new(tex3ds)
        .args(["-f", format.tex3ds(), "-r", "-z", "none", "-o"])
        .arg(&out)
        .arg(&source)
        .output()
        .ok()?
        .status
        .success();
    if !ok {
        return None;
    }
    let raw = std::fs::read(&out).ok()?;
    let decoded = texture::decode_tex3ds_raw(format, r.width, r.height, &raw)?;
    let master = png_rgba(&source)?;
    Some(texture::psnr(&master, &decoded))
}

fn png_rgba(path: &Path) -> Option<Vec<u8>> {
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(path).ok()?));
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    match info.color_type {
        png::ColorType::Rgba => Some(buf),
        png::ColorType::Rgb => Some(
            buf.as_chunks::<3>()
                .0
                .iter()
                .flat_map(|p| [p[0], p[1], p[2], 255])
                .collect(),
        ),
        _ => None,
    }
}
