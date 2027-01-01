//! `cargo xtask trim check [--platform pc|n64|3ds|web] [--lines N] [--fov deg]
//! [--dir <project>] [--json]` — every `assets/trims/<layout>.trim.ron` and
//! its sheets: strips, sizes, maps, tiling, mip bleeding with the distance it
//! shows at, and what survives on a console (issue #369, ADR 0125).
//!
//! `cargo xtask trim template <layout> --out x.png [--dir <project>]` — a
//! labelled guide to paint a sheet over.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use trino_asset_pipeline::Platform;
use trino_asset_pipeline::trim::{self, Report, View};
use trino_scene::trim::{TRIM_DIR, TRIM_SUFFIX, TrimLayout, load_layouts};

const USAGE: &str = "xtask: usage:
  cargo xtask trim check [--platform pc|n64|3ds|web] [--lines N] [--fov degrees] [--dir <project>] [--json]
  cargo xtask trim template <layout> --out <file.png> [--dir <project>]";

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    match args {
        ["check", rest @ ..] => check(root, rest),
        ["template", name, rest @ ..] => template(root, name, rest),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::FAILURE
        }
    }
}

fn usage(why: String) -> ExitCode {
    eprintln!("xtask: {why}\n{USAGE}");
    ExitCode::FAILURE
}

fn project_dir(root: &Path, dir: &str) -> PathBuf {
    let p = PathBuf::from(dir);
    if p.is_absolute() {
        p
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| root.to_path_buf())
            .join(p)
    }
}

fn check(root: &Path, args: &[&str]) -> ExitCode {
    let mut project = root.to_path_buf();
    let mut platform = Platform::Pc;
    let mut view = View::default();
    let mut json = false;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match *a {
            "--json" => json = true,
            "--platform" => match it.next().and_then(|p| Platform::parse(p)) {
                Some(p) => platform = p,
                None => return usage("--platform needs pc, n64, 3ds or web".into()),
            },
            "--lines" => match it.next().and_then(|v| v.parse().ok()) {
                Some(v) if v > 0 => view.lines = Some(v),
                _ => return usage("--lines needs the picture's height".into()),
            },
            "--fov" => match it.next().and_then(|v| v.parse::<f64>().ok()) {
                Some(v) if v > 1.0 && v < 179.0 => view.fov_y_deg = v,
                _ => return usage("--fov needs a vertical field of view, 1..179".into()),
            },
            "--dir" => match it.next() {
                Some(d) => project = project_dir(root, d),
                None => return usage("--dir needs a project folder".into()),
            },
            other => return usage(format!("unknown argument `{other}`")),
        }
    }
    let report = trim::check(&project, platform, view);
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&to_json(&report, platform, view)).unwrap()
        );
    } else {
        print_text(&report, platform, view);
    }
    if report.errors.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

fn print_text(report: &Report, platform: Platform, view: View) {
    let lines = view.lines_of(platform);
    println!(
        "trim sheets on {} ({lines} lines, {}° vertical field of view)",
        platform.key(),
        view.fov_y_deg
    );
    println!(
        "  bleed distances are for a surface seen head-on: at an angle, with little \
         anisotropic filtering, it shows closer"
    );
    if report.layouts.is_empty() && report.errors.is_empty() {
        println!("  no layouts under {TRIM_DIR}/");
    }
    for l in &report.layouts {
        let maps = if l.maps.is_empty() {
            "color".to_string()
        } else {
            format!("color, {}", l.maps.join(", "))
        };
        println!(
            "{}: {}x{} at {} px/m, maps: {maps}",
            l.name, l.size.0, l.size.1, l.density
        );
        for s in &l.sheets {
            let format = s
                .format
                .as_ref()
                .map(|(f, b)| format!(", {f} {b} B"))
                .unwrap_or_default();
            println!(
                "  {} {}x{}, {} mip level{}{format}",
                s.sheet,
                s.width,
                s.height,
                s.levels,
                if s.levels == 1 { "" } else { "s" }
            );
            for st in &s.strips {
                let bleed = match (st.bleed_level, st.bleed_from_m, st.bleed_full_m) {
                    (Some(0), ..) => "bleeds at full size".to_string(),
                    (Some(level), Some(from), Some(full)) => format!(
                        "bleeds from mip {level}: seen past {from:.1} m, whole at {full:.1} m"
                    ),
                    _ => "no level bleeds".to_string(),
                };
                println!(
                    "    {:<10} y {:>4} h {:>4} pad {:>2}{}  {} texels ({} used)  {}",
                    st.name,
                    st.y,
                    st.h,
                    st.pad,
                    if st.bevel { " bevel" } else { "" },
                    st.texels,
                    st.used_texels,
                    match &st.lost {
                        Some(why) => format!("LOST: {why}"),
                        None => bleed,
                    }
                );
            }
        }
    }
    for (name, m) in &report.models {
        println!(
            "models/{name}: {} triangles on `{}` ({}), {} with a finding",
            m.faces(),
            m.layout,
            m.sheet,
            m.issues.len()
        );
    }
    for w in &report.warnings {
        println!("  warning: {w}");
    }
    for e in &report.errors {
        println!("  ERROR: {e}");
    }
    if report.errors.is_empty() {
        println!("  OK");
    }
}

fn to_json(report: &Report, platform: Platform, view: View) -> serde_json::Value {
    let layouts: Vec<_> = report
        .layouts
        .iter()
        .map(|l| {
            let sheets: Vec<_> = l
                .sheets
                .iter()
                .map(|s| {
                    let strips: Vec<_> = s
                        .strips
                        .iter()
                        .map(|st| {
                            serde_json::json!({
                                "name": st.name, "y": st.y, "h": st.h, "pad": st.pad,
                                "bevel": st.bevel, "texels": st.texels,
                                "used_texels": st.used_texels,
                                "survives": st.lost.is_none(), "lost": st.lost,
                                "bleed_mip": st.bleed_level,
                                "bleed_from_m": st.bleed_from_m,
                                "bleed_full_m": st.bleed_full_m,
                            })
                        })
                        .collect();
                    serde_json::json!({
                        "sheet": s.sheet, "width": s.width, "height": s.height,
                        "mip_levels": s.levels,
                        "format": s.format.as_ref().map(|f| f.0.clone()),
                        "bytes": s.format.as_ref().map(|f| f.1),
                        "strips": strips,
                    })
                })
                .collect();
            serde_json::json!({
                "name": l.name, "size": [l.size.0, l.size.1], "density": l.density,
                "maps": l.maps, "sheets": sheets,
            })
        })
        .collect();
    let models: Vec<_> = report
        .models
        .iter()
        .map(|(name, m)| {
            serde_json::json!({
                "model": format!("models/{name}"), "layout": m.layout, "sheet": m.sheet,
                "triangles": m.faces(), "findings": m.issues.len(),
            })
        })
        .collect();
    serde_json::json!({
        "ok": report.errors.is_empty(),
        "bleed_view": "head-on",
        "models": models,
        "platform": platform.key(),
        "lines": view.lines_of(platform),
        "fov_y_degrees": view.fov_y_deg,
        "layouts": layouts,
        "errors": report.errors,
        "warnings": report.warnings,
    })
}

fn template(root: &Path, name: &str, args: &[&str]) -> ExitCode {
    let mut project = root.to_path_buf();
    let mut out = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match *a {
            "--out" => match it.next() {
                Some(p) => out = Some(project_dir(root, p)),
                None => return usage("--out needs a file".into()),
            },
            "--dir" => match it.next() {
                Some(d) => project = project_dir(root, d),
                None => return usage("--dir needs a project folder".into()),
            },
            other => return usage(format!("unknown argument `{other}`")),
        }
    }
    let Some(out) = out else {
        return usage("template needs --out <file.png>".into());
    };
    let (layouts, errors) = load_layouts(&project);
    let Some((_, layout)) = layouts.iter().find(|l| l.0 == name) else {
        for e in errors {
            eprintln!("error: {e}");
        }
        let names: Vec<&str> = layouts.iter().map(|l| l.0.as_str()).collect();
        eprintln!(
            "error: no layout `{name}` ({TRIM_DIR}/{name}{TRIM_SUFFIX}); there are: {}",
            names.join(", ")
        );
        return ExitCode::FAILURE;
    };
    match write(layout, &out) {
        Ok(()) => {
            println!("wrote {}", out.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn write(layout: &TrimLayout, out: &Path) -> Result<(), String> {
    let (w, h, rgba) = trim::template(layout);
    trim::write_png(out, w, h, &rgba)
}
