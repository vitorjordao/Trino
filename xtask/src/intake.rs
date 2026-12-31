//! `cargo xtask model intake <file.glb> [--as prop|character] [--height m] [--json]`
//! — what a generated or downloaded model is good for, before anyone spends a
//! day on it (issue #403). It measures the file as the engine would load it
//! and gives one verdict with its reason. It writes nothing: neither the file
//! nor the project changes.

use std::collections::HashMap;
use std::path::Path;
use std::process::ExitCode;

use serde_json::{Value, json};
use trino_asset_pipeline::topology::{
    Check, OpenBorder, Profile, Severity, TopologyOptions, TopologyReport, analyze,
};
use trino_asset_pipeline::{ModelOptions, SkinBudget, bake_model, intake, joint_names};
use trino_core::perf::{FRAME_30FPS_US, N64_COST};
use trino_core::{Caps, Mesh};

const USAGE: &str = "xtask: usage:
  cargo xtask model intake <file.glb|.gltf> [--as prop|character] [--height <metres>] [--json]
    (--as: a file with a skeleton is a character, any other a prop; exits 0 whenever it gives a verdict)";

// The thresholds, printed with every report. `tools/blender/mesh_tools.py`
// (`clean`) repairs by the same `WELD`, `HOLE_*` and `TINY_SHARE`.

/// Vertices closer than this are one, metres.
const WELD: f32 = 1e-4;
/// A hole a script may close: at most this many edges...
const HOLE_EDGES: usize = 8;
/// ...and at most this share of the model's diagonal. A box without its lid
/// has a hole of four edges, and may be meant.
const HOLE_SHARE: f32 = 0.25;
/// A loose piece smaller than this share of the diagonal is debris.
const TINY_SHARE: f32 = 0.02;
/// Triangles of one model close to the camera, on the PC and the Web.
const PROP_TRIS: usize = 10_000;
const CHARACTER_TRIS: usize = 30_000;
/// A defect hidden by the distance is only worth it while the model itself
/// is still this many pixels.
const FAR_PIXELS: f32 = 16.0;
/// More edges than this share without a neighbour: loose triangles.
const SOUP_SHARE: f32 = 0.3;
/// Sizes believable without `--height`, metres.
const PROP_SIZE: (f32, f32) = (0.02, 50.0);
const CHARACTER_SIZE: (f32, f32) = (0.3, 4.0);
/// How far from `--height` still counts as that height.
const HEIGHT_SLACK: f32 = 0.02;
/// Triangle pairs the search for buried faces may look at.
const INNER_WORK: usize = 60_000_000;
/// A character with more buried faces than this needs its edges made again.
const INNER_SHARE: f32 = 0.05;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Use {
    Prop,
    Character,
}

impl Use {
    fn name(self) -> &'static str {
        match self {
            Use::Prop => "prop",
            Use::Character => "character",
        }
    }

    fn budget(self) -> usize {
        match self {
            Use::Prop => PROP_TRIS,
            Use::Character => CHARACTER_TRIS,
        }
    }

    fn sizes(self) -> (f32, f32) {
        match self {
            Use::Prop => PROP_SIZE,
            Use::Character => CHARACTER_SIZE,
        }
    }
}

/// Something that keeps the model from passing as it is.
struct Defect {
    what: String,
    /// How big it looks, metres.
    size: f32,
    /// What `mesh_tools.clean` does about it; `None`: a script can't.
    fix: Option<String>,
}

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    let mut file = None;
    let (mut wanted, mut height, mut as_json) = (None, None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match *a {
            "--json" => as_json = true,
            "--as" => match it.next().copied() {
                Some("prop") => wanted = Some(Use::Prop),
                Some("character") => wanted = Some(Use::Character),
                _ => return usage("--as needs prop or character"),
            },
            "--height" => match it.next().and_then(|v| v.parse::<f32>().ok()) {
                Some(h) if h.is_finite() && h > 0.0 => height = Some(h),
                _ => return usage("--height needs metres above 0"),
            },
            f if f.starts_with("--") => return usage(&format!("unknown flag `{f}`")),
            f if file.is_none() => file = Some(f),
            f => return usage(&format!("one file at a time (`{f}`)")),
        }
    }
    let Some(file) = file else {
        return usage("no file");
    };
    let path = std::env::current_dir()
        .unwrap_or_else(|_| root.to_path_buf())
        .join(file);
    if !path.is_file() {
        eprintln!("error: {}: no such file", path.display());
        return ExitCode::FAILURE;
    }
    let mut report = measure(&path, wanted, height);
    report["file"] = json!(file);
    report["thresholds"] = thresholds();
    shorten(&mut report);
    if as_json {
        println!("{}", serde_json::to_string_pretty(&report).unwrap());
    } else {
        print!("{}", text(&report));
    }
    ExitCode::SUCCESS
}

fn usage(why: &str) -> ExitCode {
    eprintln!("xtask: {why}\n{USAGE}");
    ExitCode::FAILURE
}

/// The `f32`s as people write them: 0.02, not 0.019999999552965164.
fn shorten(v: &mut Value) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(shorten),
        Value::Object(o) => o.values_mut().for_each(shorten),
        Value::Number(n) if n.is_f64() => {
            let short = n.as_f64().map(|x| (x as f32).to_string());
            if let Some(x) = short.and_then(|s| s.parse::<f64>().ok()) {
                *v = json!(x);
            }
        }
        _ => {}
    }
}

fn thresholds() -> Value {
    json!({
        "weld_m": WELD,
        "hole_edges": HOLE_EDGES,
        "hole_share_of_diagonal": HOLE_SHARE,
        "debris_share_of_diagonal": TINY_SHARE,
        "prop_triangles": PROP_TRIS,
        "character_triangles": CHARACTER_TRIS,
        "far_min_pixels": FAR_PIXELS,
        "loose_edge_share": SOUP_SHARE,
        "prop_size_m": [PROP_SIZE.0, PROP_SIZE.1],
        "character_size_m": [CHARACTER_SIZE.0, CHARACTER_SIZE.1],
        "character_buried_share": INNER_SHARE,
        "field_of_view_deg": 60,
    })
}

fn verdict(name: &str, reason: String) -> Value {
    json!({ "verdict": name, "reason": reason, "far": null })
}

fn measure(path: &Path, wanted: Option<Use>, height: Option<f32>) -> Value {
    let source = match intake::read(path) {
        Ok(s) => s,
        Err(e) => return verdict("no", format!("the file does not open: {e}")),
    };
    let used = wanted.unwrap_or(match source.skin {
        Some(_) => Use::Character,
        None => Use::Prop,
    });
    let textures = textures(&source.images);
    let skin = source.skin.map(|s| {
        json!({ "joints": s.joints, "most_weights": s.most_weights,
                "unweighted_vertices": s.unweighted })
    });
    let with = |mut v: Value| {
        v["as"] = json!(used.name());
        v["textures"] = textures.clone();
        v["skin"] = json!(skin);
        v
    };

    let opts = ModelOptions {
        smooth: true,
        weights: 4,
        ..ModelOptions::default()
    };
    let blob = match bake_model(path, &opts) {
        Ok(b) => b,
        // Two refusals of the bake that a script mends. Nothing else could be
        // measured, so the verdict asks for a second look.
        Err(e) if e.contains("has no NORMAL") => {
            return with(verdict(
                "clean",
                "it has no normals, which the bake needs: clean and export it, then ask again \
                 (nothing else was measured)"
                    .into(),
            ));
        }
        Err(e) if e.contains("u16 index space") => {
            return with(verdict(
                "clean",
                format!(
                    "too many vertices to load: reduce it to {} triangles, then ask again \
                     (nothing else was measured; the bake says: {e})",
                    used.budget()
                ),
            ));
        }
        Err(e) => return with(verdict("no", format!("it does not bake: {e}"))),
    };
    let mesh = match Mesh::from_tmdl(&blob) {
        Ok(m) => m,
        Err(e) => return with(verdict("no", format!("it does not load: {e:?}"))),
    };
    let names = joint_names(path, &opts).unwrap_or_default();
    with(judge(path, &mesh, blob.len(), used, height, &names))
}

fn judge(
    path: &Path,
    mesh: &Mesh<'_>,
    bytes: usize,
    used: Use,
    height: Option<f32>,
    names: &[String],
) -> Value {
    let tris = mesh.index_count / 3;
    let (lo, hi) = bounds(mesh);
    let size = [hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2]];
    let mut defects: Vec<Defect> = Vec::new();
    let mut notes: Vec<String> = Vec::new();

    // Which way up. A character is as tall as it is wide at most (its arms
    // out); one much longer front to back lies on it.
    let lying = used == Use::Character && size[2] > 1.3 * size[1] && size[2] > size[0];
    let tall = if lying { size[2] } else { size[1] };
    if lying {
        defects.push(Defect {
            what: format!(
                "it lies along Z ({:.2} m) instead of standing on Y",
                size[2]
            ),
            size: tall,
            fix: Some("turn the object to stand on Y".into()),
        });
    }

    // Scale: the height asked for, else a believable size.
    let longest = size.iter().copied().fold(0.0f32, f32::max);
    let mut scale = 1.0;
    if let Some(h) = height {
        if tall > 0.0 && (tall / h - 1.0).abs() > HEIGHT_SLACK {
            scale = h / tall;
            defects.push(Defect {
                what: format!("it is {tall:.3} m tall, not {h} m"),
                size: longest,
                fix: Some(format!("scale by {scale:.4}")),
            });
        }
    } else {
        let (least, most) = used.sizes();
        if longest < least || longest > most {
            defects.push(Defect {
                what: format!(
                    "{longest:.3} m is no size for a {} ({least} to {most} m)",
                    used.name()
                ),
                size: longest,
                fix: Some("scale it (say how tall with --height)".into()),
            });
            // Judge the rest at a believable size: a file in centimetres.
            scale = 1.0 / longest.max(1e-6);
        }
    }
    let base = if lying { lo[2] } else { lo[1] };
    if base.abs() > 0.02 * tall {
        notes.push(format!(
            "its base is at {base:.3} m, not 0: scenes stand models on their origin"
        ));
    }

    // Topology, in the file's own units: as it is, and as the weld leaves it.
    let blended =
        mesh.has_wide_skin() || (0..mesh.vertex_count).any(|i| mesh.blend_of(i).is_some());
    let bends = used == Use::Character && (blended || mesh.joint_count() == 0);
    let profile = match (used, bends) {
        (Use::Prop, _) => Profile::Prop,
        (Use::Character, true) => Profile::Bends,
        (Use::Character, false) => Profile::Rigid,
    };
    let look = |profile: Profile, eps: Option<f32>| {
        analyze(
            mesh,
            &TopologyOptions {
                profile: Some(profile),
                weld_eps: eps,
                joint_names: names,
                ..TopologyOptions::default()
            },
        )
    };
    let raw = look(profile, None);
    let weld = WELD / scale;
    let topo = if raw.passes() || raw.weld_eps >= weld {
        raw
    } else {
        let welded = look(profile, Some(weld));
        let gone = raw.visible_open_borders() > welded.visible_open_borders()
            || raw.islands.len() > welded.islands.len();
        if gone {
            defects.push(Defect {
                what: format!(
                    "{} vertices apart by less than {} mm leave it open",
                    raw.welded_vertices - welded.welded_vertices,
                    WELD * 1000.0
                ),
                size: WELD,
                fix: Some("weld".into()),
            });
        }
        welded
    };
    let shape = Shape::new(mesh, topo.weld_eps);
    let diagonal = len(size).max(1e-6);
    let parts = shape.parts(diagonal);
    let profile = find_defects(&topo, &shape, &parts, diagonal, &mut defects, &mut notes);

    // Which side of each face is outside: buried faces, and parts turned
    // inside out.
    let sides = (topo.inconsistent_orientation == 0 && topo.visible_open_borders() == 0)
        .then(|| shape.sides());
    if let Some(Sides { tested, buried, .. }) = sides
        && buried > 0
    {
        let share = buried as f32 / tested as f32;
        let line = format!(
            "{:.0}% of its faces are inside the model ({buried} of {tested} looked at)",
            share * 100.0
        );
        if used == Use::Character && bends && share > INNER_SHARE {
            defects.push(Defect {
                what: line,
                size: diagonal,
                fix: None,
            });
        } else {
            notes.push(format!("{line}: paid for and never seen"));
        }
    }
    if let Some(Sides { tested, inward, .. }) = sides
        && inward > 0
    {
        defects.push(Defect {
            what: format!(
                "{:.0}% of its faces point inward",
                100.0 * inward as f32 / tested as f32
            ),
            size: diagonal,
            fix: Some("turn the faces out".into()),
        });
    }

    let budget = used.budget();
    if tris > budget {
        defects.push(Defect {
            what: format!("{tris} triangles, over the {budget} of a {}", used.name()),
            size: (2.0 * shape.area() / budget as f32).sqrt(),
            fix: Some(format!("reduce to {budget} triangles")),
        });
    }

    // Sizes above are the file's; people read metres.
    for d in &mut defects {
        d.size *= scale;
    }
    let edges_open: usize = topo.open_borders.iter().map(|b| b.edges).sum();
    let loose = edges_open as f32 / (3 * tris).max(1) as f32;
    let mut out = decide(
        used,
        bends,
        mesh.joint_count(),
        loose,
        diagonal * scale,
        profile,
        &defects,
    );
    let borders: Vec<Value> = topo
        .open_borders
        .iter()
        .filter(|b| !b.hidden)
        .take(8)
        .map(|b| {
            json!({ "edges": b.edges, "length_m": b.length * scale, "center": b.center,
                    "region": b.region })
        })
        .collect();
    out["size_m"] = json!(size);
    out["up"] = json!(if lying { "z" } else { "y" });
    out["base_m"] = json!(base);
    out["scale"] = json!(scale);
    out["triangles"] = json!(tris);
    out["vertices"] = json!(mesh.vertex_count);
    out["topology"] = json!({
        "profile": profile.as_str(),
        "weld_m": topo.weld_eps * scale,
        "islands": topo.islands.len(),
        "open_borders": topo.visible_open_borders(),
        "largest_borders": borders,
        "non_manifold_edges": topo.non_manifold_edges,
        "doubled_triangles": topo.doubled_triangles,
        "two_sided_triangles": topo.two_sided_triangles,
        "inconsistent_edges": topo.inconsistent_orientation,
        "slivers": topo.slivers,
        // `null`: with open borders or mixed faces there is no inside.
        "inner_faces": sides.map(|s| json!({ "found": s.buried, "tested": s.tested })),
    });
    let humanoid = (!names.is_empty()).then(|| {
        let h = trino_asset_pipeline::humanoid::check(names);
        json!({
            "ok": h.is_humanoid,
            "summary": h.summary(),
            "joints": [h.core_present, h.core_total],
            "fingers": [h.fingers_present, h.fingers_total],
            "face": [h.face_present, h.face_total],
            "missing": h.missing_required,
            "missing_optional": h.missing_optional_core,
            "other": h.extras_unknown,
        })
    });
    out["skeleton"] = json!({
        "joints": mesh.joint_count(),
        "names": names,
        "blends": blended,
        "bend_test": if bends { "not run" } else { "not needed" },
        "humanoid": humanoid,
    });
    out["cost"] = cost(path, mesh, bytes);
    out["defects"] = defects
        .iter()
        .map(|d| json!({ "what": d.what, "size_m": d.size, "fix": d.fix }))
        .collect();
    out["notes"] = json!(notes);
    out
}

/// What the topology found, as things a script mends and things it can't.
/// Gives the profile the model is held to: a prop of several closed parts
/// passes as `rigid`, the profile for parts.
fn find_defects(
    topo: &TopologyReport,
    shape: &Shape,
    parts: &[Part],
    diagonal: f32,
    defects: &mut Vec<Defect>,
    notes: &mut Vec<String>,
) -> Profile {
    let mut profile = topo.profile;
    let across = |b: &OpenBorder| b.length / std::f32::consts::PI;
    let (small, open): (Vec<&OpenBorder>, Vec<&OpenBorder>) = topo
        .open_borders
        .iter()
        .filter(|b| !b.hidden)
        .partition(|b| {
            b.closed_loop && b.edges <= HOLE_EDGES && across(b) <= HOLE_SHARE * diagonal
        });
    if let Some(worst) = open.iter().max_by(|a, b| across(a).total_cmp(&across(b))) {
        let more = match open.len() {
            1 => "an open border".to_string(),
            n => format!("{n} open borders, the largest"),
        };
        defects.push(Defect {
            what: format!(
                "{more} of {} edges in `{}`, {:.0}% of the model across",
                worst.edges,
                worst.region,
                100.0 * across(worst) / diagonal
            ),
            size: across(worst),
            fix: None,
        });
    }
    if !small.is_empty() {
        defects.push(Defect {
            what: format!("{} small hole(s)", small.len()),
            size: small.iter().map(|b| across(b)).fold(0.0, f32::max),
            fix: Some("fill the small holes".into()),
        });
    }

    let debris = parts.iter().filter(|p| p.debris);
    let (n, biggest) = debris.fold((0, 0.0f32), |(n, s), p| (n + 1, s.max(p.across)));
    if n > 0 {
        defects.push(Defect {
            what: format!("{n} loose speck(s)"),
            size: biggest,
            fix: Some("drop the specks".into()),
        });
    }
    let whole = parts.len() - n;
    if whole > 1 {
        match profile {
            Profile::Prop => {
                profile = Profile::Rigid;
                notes.push(format!(
                    "{whole} separate parts: it is held to the `rigid` profile, not `prop`"
                ));
            }
            Profile::Bends => defects.push(Defect {
                what: format!("{whole} separate parts, where one skin should bend"),
                size: diagonal,
                fix: None,
            }),
            Profile::Rigid => {}
        }
    }

    if topo.non_manifold_edges > 0 {
        defects.push(Defect {
            what: format!(
                "{} edge(s) shared by three faces or more",
                topo.non_manifold_edges
            ),
            size: shape.crowded_edge(),
            fix: None,
        });
    }
    if topo.doubled_triangles > 0 {
        defects.push(Defect {
            what: format!("{} doubled face(s)", topo.doubled_triangles),
            size: 0.0,
            fix: Some("drop the doubled faces".into()),
        });
    }
    if topo.inconsistent_orientation > 0 {
        defects.push(Defect {
            what: format!(
                "neighbours face opposite sides at {} edge(s)",
                topo.inconsistent_orientation
            ),
            size: diagonal,
            fix: Some("turn the faces out".into()),
        });
    }
    if topo.slivers > 0 {
        let failing = topo
            .findings
            .iter()
            .any(|f| f.check == Check::Slivers && f.severity == Severity::Error);
        if failing {
            defects.push(Defect {
                what: format!("{} sliver(s), which fold when it bends", topo.slivers),
                size: 0.0,
                fix: None,
            });
        } else {
            notes.push(format!("{} sliver(s) under 1 degree", topo.slivers));
        }
    }
    if topo.two_sided_triangles > 0 {
        notes.push(format!(
            "{} face(s) drawn from both sides by a second one",
            topo.two_sided_triangles
        ));
    }
    profile
}

/// Metres from which one pixel covers `size`, on a picture `lines` tall
/// (60 degrees, `Camera3::DEFAULT`).
fn pixel_distance(size: f32, lines: f32) -> f32 {
    size * lines / (2.0 * 30.0f32.to_radians().tan())
}

fn decide(
    used: Use,
    bends: bool,
    joints: usize,
    loose: f32,
    diagonal: f32,
    profile: Profile,
    defects: &[Defect],
) -> Value {
    if loose > SOUP_SHARE {
        return verdict(
            "no",
            format!(
                "loose triangles, not a surface: {:.0}% of its edges have no neighbour even \
                 after welding",
                loose * 100.0
            ),
        );
    }
    let list = |d: &[&Defect]| {
        let whats: Vec<&str> = d.iter().map(|d| d.what.as_str()).collect();
        whats.join("; ")
    };
    let (mend, hard): (Vec<&Defect>, Vec<&Defect>) = defects.iter().partition(|d| d.fix.is_some());
    let fixes: Vec<&str> = mend.iter().filter_map(|d| d.fix.as_deref()).collect();

    if used == Use::Character && bends {
        if !hard.is_empty() {
            return verdict("shape", format!("{}; needs model bend", list(&hard)));
        }
        if joints == 0 {
            return verdict(
                "shape",
                "it has no skeleton and nothing shows loops at its joints; needs model bend".into(),
            );
        }
        let first = if fixes.is_empty() {
            "nothing to repair".to_string()
        } else {
            fixes.join(", ")
        };
        return verdict("clean", format!("{first}; needs model bend"));
    }
    if hard.is_empty() {
        return if mend.is_empty() {
            verdict(
                "ready",
                format!("it passes the `{}` profile as it is", profile.as_str()),
            )
        } else {
            verdict("clean", format!("{} ({})", fixes.join(", "), list(&mend)))
        };
    }
    // What a script can't mend must be under a pixel. The biggest one says
    // from where: at the smallest one's distance the others still show. Over
    // the budget, so must a triangle of the budget's size.
    let worst = defects
        .iter()
        .filter(|d| d.fix.is_none() || d.what.contains("over the"))
        .map(|d| d.size)
        .fold(0.0f32, f32::max);
    let pixels = diagonal / worst.max(1e-9);
    if used == Use::Character || pixels < FAR_PIXELS {
        return verdict(
            "shape",
            format!(
                "{}: where a pixel hides that, the model is {pixels:.0} pixels",
                list(&hard)
            ),
        );
    }
    let (hd, console) = (pixel_distance(worst, 1080.0), pixel_distance(worst, 240.0));
    let mut v = verdict(
        "far",
        format!(
            "from {hd:.1} m at 1080p, {console:.1} m at 240p, a pixel covers its worst defect \
             ({worst:.3} m): {}",
            list(&hard)
        ),
    );
    v["far"] = json!({
        "defect_m": worst,
        "from_m_1080p": hd,
        "from_m_240p": console,
        "model_pixels": pixels,
        "rigid": true,
    });
    v
}

/// Per target: whether it bakes there and what `model inspect` says a draw
/// costs. Only the N64 has a time model; the others give their share of
/// `Caps::max_tris_per_frame`.
fn cost(path: &Path, mesh: &Mesh<'_>, bytes: usize) -> Value {
    let tris = mesh.index_count / 3;
    let console = bake_model(
        path,
        &ModelOptions {
            budget: SkinBudget::of(trino_asset_pipeline::Platform::N64),
            ..ModelOptions::default()
        },
    );
    let mut out = serde_json::Map::new();
    for (name, caps) in [
        ("pc", Caps::PC),
        ("web", Caps::WEB),
        ("3ds", Caps::N3DS),
        ("n64", Caps::N64),
    ] {
        let wide = matches!(name, "pc" | "web");
        let (kb, error) = match (&console, wide) {
            (_, true) => (Some(bytes / 1024), None),
            (Ok(b), _) => (Some(b.len() / 1024), None),
            (Err(e), _) => (None, Some(e.clone())),
        };
        let cap = caps.max_tris_per_frame;
        let share = (cap != u32::MAX).then_some(100.0 * tris as f32 / cap as f32);
        let us =
            (name == "n64").then(|| N64_COST.mesh_draw_us(mesh.vertex_count as u32, tris as u32));
        out.insert(
            name.into(),
            json!({
                "baked_kb": kb,
                "error": error,
                "frame_triangles_percent": share,
                "draw_us": us,
                "frame_30fps_percent": us.map(|us| 100.0 * us as f32 / FRAME_30FPS_US as f32),
            }),
        );
    }
    Value::Object(out)
}

/// Every image with what it takes in memory, in the format each target would
/// most likely give an opaque color texture (`texture inspect` measures it).
fn textures(images: &[(u32, u32)]) -> Value {
    let texels: u64 = images
        .iter()
        .map(|&(w, h)| u64::from(w) * u64::from(h))
        .sum();
    let sizes: Vec<Value> = images.iter().map(|&(w, h)| json!([w, h])).collect();
    let over = |caps: &Caps| {
        images
            .iter()
            .filter(|&&(w, h)| w.max(h) > u32::from(caps.max_texture_dim))
            .count()
    };
    // The N64 samples from 4 KB of texture memory; CI4 leaves half of it.
    let tmem = images
        .iter()
        .filter(|&&(w, h)| u64::from(w) * u64::from(h) / 2 > 2048)
        .count();
    json!({
        "count": images.len(),
        "sizes": sizes,
        "memory": {
            "pc": { "format": "BC1", "kb": texels / 2 / 1024, "too_big": over(&Caps::PC) },
            "web": { "format": "BC1 or ETC1", "kb": texels / 2 / 1024, "too_big": over(&Caps::WEB) },
            "3ds": { "format": "ETC1", "kb": texels / 2 / 1024, "too_big": over(&Caps::N3DS) },
            "n64": { "format": "CI4", "kb": texels / 2 / 1024, "too_big": tmem },
        },
    })
}

fn bounds(mesh: &Mesh<'_>) -> ([f32; 3], [f32; 3]) {
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for i in 0..mesh.vertex_count {
        let p = mesh.position(i);
        for (k, v) in [p.x, p.y, p.z].into_iter().enumerate() {
            lo[k] = lo[k].min(v);
            hi[k] = hi[k].max(v);
        }
    }
    (lo, hi)
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn len(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}

/// One connected piece.
struct Part {
    across: f32,
    debris: bool,
}

/// The welded triangles, for what the topology report leaves out: how big a
/// piece or a defect is, and which side of a face is outside.
struct Shape {
    at: Vec<[f32; 3]>,
    tris: Vec<[usize; 3]>,
}

impl Shape {
    fn new(mesh: &Mesh<'_>, eps: f32) -> Shape {
        // Cells as wide as the tolerance: a neighbour is one cell away.
        let cell = |p: [f32; 3]| p.map(|v| (f64::from(v) / f64::from(eps)).floor() as i64);
        let mut cells: HashMap<[i64; 3], Vec<usize>> = HashMap::new();
        let mut at: Vec<[f32; 3]> = Vec::new();
        let mut to = Vec::with_capacity(mesh.vertex_count);
        for i in 0..mesh.vertex_count {
            let p = mesh.position(i);
            let p = [p.x, p.y, p.z];
            let c = cell(p);
            let near = (0..27).find_map(|n| {
                let key = [c[0] + n % 3 - 1, c[1] + n / 3 % 3 - 1, c[2] + n / 9 - 1];
                let there = cells.get(&key)?;
                there.iter().copied().find(|&w| len(sub(at[w], p)) <= eps)
            });
            to.push(near.unwrap_or_else(|| {
                at.push(p);
                cells.entry(c).or_default().push(at.len() - 1);
                at.len() - 1
            }));
        }
        let tris = (0..mesh.index_count / 3)
            .map(|t| [0, 1, 2].map(|k| to[mesh.index(t * 3 + k) as usize]))
            .filter(|t| t[0] != t[1] && t[1] != t[2] && t[2] != t[0])
            .collect();
        Shape { at, tris }
    }

    fn corners(&self, t: usize) -> [[f32; 3]; 3] {
        self.tris[t].map(|v| self.at[v])
    }

    fn area(&self) -> f32 {
        (0..self.tris.len())
            .map(|t| {
                let [a, b, c] = self.corners(t);
                0.5 * len(cross(sub(b, a), sub(c, a)))
            })
            .sum()
    }

    fn parts(&self, diagonal: f32) -> Vec<Part> {
        let mut root: Vec<usize> = (0..self.at.len()).collect();
        fn find(root: &mut [usize], mut v: usize) -> usize {
            while root[v] != v {
                root[v] = root[root[v]];
                v = root[v];
            }
            v
        }
        for t in &self.tris {
            for (a, b) in [(t[0], t[1]), (t[1], t[2])] {
                let (a, b) = (find(&mut root, a), find(&mut root, b));
                root[a] = b;
            }
        }
        let mut boxes: HashMap<usize, ([f32; 3], [f32; 3])> = HashMap::new();
        for t in &self.tris {
            let r = find(&mut root, t[0]);
            let (lo, hi) = boxes.entry(r).or_insert(([f32::MAX; 3], [f32::MIN; 3]));
            for &v in t {
                for k in 0..3 {
                    lo[k] = lo[k].min(self.at[v][k]);
                    hi[k] = hi[k].max(self.at[v][k]);
                }
            }
        }
        boxes
            .into_values()
            .map(|(lo, hi)| len(sub(hi, lo)))
            .map(|across| Part {
                across,
                debris: across < TINY_SHARE * diagonal,
            })
            .collect()
    }

    /// The longest reach of the smallest face at any edge three share: how
    /// far a fin sticks out.
    fn crowded_edge(&self) -> f32 {
        let mut edges: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
        for (i, t) in self.tris.iter().enumerate() {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                edges.entry((a.min(b), a.max(b))).or_default().push(i);
            }
        }
        let reach = |t: usize| {
            let [a, b, c] = self.corners(t);
            len(sub(a, b)).max(len(sub(b, c))).max(len(sub(c, a)))
        };
        edges
            .values()
            .filter(|f| f.len() > 2)
            .map(|f| f.iter().map(|&t| reach(t)).fold(f32::MAX, f32::min))
            .fold(0.0, f32::max)
    }

    /// How many times the surface wraps `p`: 0 outside, 1 inside.
    fn winding(&self, p: [f32; 3]) -> f32 {
        let mut sum = 0.0f64;
        for t in 0..self.tris.len() {
            let [a, b, c] = self.corners(t).map(|v| sub(v, p));
            let (la, lb, lc) = (len(a), len(b), len(c));
            let over = dot(a, cross(b, c));
            let under = la * lb * lc + dot(a, b) * lc + dot(b, c) * la + dot(c, a) * lb;
            sum += 2.0 * f64::from(over).atan2(f64::from(under));
        }
        (sum / (4.0 * std::f64::consts::PI)) as f32
    }

    /// What each face has in front of it; evenly spread ones when there are
    /// too many for all.
    fn sides(&self) -> Sides {
        let n = self.tris.len();
        let step = n.div_ceil((INNER_WORK / n.max(1)).max(64)).max(1);
        let mut out = Sides::default();
        for t in (0..n).step_by(step) {
            let [a, b, c] = self.corners(t);
            let normal = cross(sub(b, a), sub(c, a));
            let l = len(normal);
            if l <= 0.0 {
                continue;
            }
            // A hair off the face, by its own size.
            let off = 1e-3 / l.sqrt();
            let front = [0, 1, 2].map(|k| (a[k] + b[k] + c[k]) / 3.0 + off * normal[k]);
            // Open air is 0. Another part around it adds 1, and only the
            // face's own part turned inside out takes 1 away.
            let around = self.winding(front);
            out.tested += 1;
            out.buried += usize::from(around > 0.5);
            out.inward += usize::from(around < -0.5);
        }
        out
    }
}

#[derive(Clone, Copy, Default)]
struct Sides {
    tested: usize,
    buried: usize,
    inward: usize,
}

fn text(r: &Value) -> String {
    let mut s = format!("{}\n", r["file"].as_str().unwrap_or_default());
    let num = |v: &Value| v.as_f64().unwrap_or(0.0);
    if let Some(size) = r["size_m"].as_array() {
        s += &format!(
            "  as a {}: {:.3} x {:.3} x {:.3} m, up {}, base at {:.3} m, scale to use {:.4}\n",
            r["as"].as_str().unwrap_or("?"),
            num(&size[0]),
            num(&size[1]),
            num(&size[2]),
            r["up"].as_str().unwrap_or("?"),
            num(&r["base_m"]),
            num(&r["scale"]),
        );
        let t = &r["topology"];
        s += &format!(
            "  {} triangles, {} vertices\n  after welding ({} profile): {} island(s), {} open \
             border(s), {} edge(s) with 3+ faces, {} doubled, {} mixed edge(s), {} sliver(s), \
             inner faces: {}\n",
            r["triangles"],
            r["vertices"],
            t["profile"].as_str().unwrap_or("?"),
            t["islands"],
            t["open_borders"],
            t["non_manifold_edges"],
            t["doubled_triangles"],
            t["inconsistent_edges"],
            t["slivers"],
            match &t["inner_faces"] {
                Value::Null => "not measured (it has no clear inside)".to_string(),
                i => format!("{} of {} looked at", i["found"], i["tested"]),
            }
        );
    }
    let tex = &r["textures"];
    if tex["count"].as_u64().unwrap_or(0) > 0 {
        let sizes: Vec<String> = tex["sizes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|i| format!("{}x{}", i[0], i[1]))
            .collect();
        s += &format!("  {} texture(s): {}\n", tex["count"], sizes.join(", "));
        for (name, m) in tex["memory"].as_object().into_iter().flatten() {
            let big = m["too_big"].as_u64().unwrap_or(0);
            s += &format!(
                "    {name}: {} KB as {}{}\n",
                m["kb"],
                m["format"].as_str().unwrap_or("?"),
                if big > 0 {
                    format!(", {big} too big for it")
                } else {
                    String::new()
                }
            );
        }
    } else if !tex.is_null() {
        s += "  no textures\n";
    }
    if r["skeleton"]["joints"].as_u64().unwrap_or(0) > 0 {
        let names: Vec<&str> = r["skeleton"]["names"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        s += &format!(
            "  skeleton: {} joint(s): {}\n",
            r["skeleton"]["joints"],
            names.join(", ")
        );
        if let Some(summary) = r["skeleton"]["humanoid"]["summary"].as_str() {
            s += &format!("  {summary}\n");
        }
    }
    if !r["skin"].is_null() {
        s += &format!(
            "  skin: up to {} weight(s) a vertex, {} vertices without any; bend test: {}\n",
            r["skin"]["most_weights"],
            r["skin"]["unweighted_vertices"],
            r["skeleton"]["bend_test"].as_str().unwrap_or("not run"),
        );
    }
    for (name, c) in r["cost"].as_object().into_iter().flatten() {
        s += &format!("  {name}: ");
        s += &match c["error"].as_str() {
            Some(e) => format!("does not bake: {e}"),
            None => format!("{} KB baked", c["baked_kb"]),
        };
        if let Some(p) = c["frame_triangles_percent"].as_f64() {
            s += &format!(", {p:.1}% of a frame's triangles");
        }
        if let Some(us) = c["draw_us"].as_f64() {
            s += &format!(
                ", ~{:.1} ms a draw ({:.0}% of a 30 fps frame)",
                us / 1000.0,
                num(&c["frame_30fps_percent"])
            );
        }
        s.push('\n');
    }
    for n in r["notes"].as_array().into_iter().flatten() {
        s += &format!("  note: {}\n", n.as_str().unwrap_or_default());
    }
    let t: Vec<String> = r["thresholds"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| format!("{k} {v}"))
        .collect();
    s += &format!("  thresholds: {}\n", t.join(", "));
    s += &format!(
        "  {}: {}\n",
        r["verdict"].as_str().unwrap_or("?"),
        r["reason"].as_str().unwrap_or("?")
    );
    s
}
