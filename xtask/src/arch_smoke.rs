//! `cargo xtask blender arch-smoke [--no-render] [--json]` — the building
//! helpers (`tools/blender/arch_tools.py`, issue #371, ADR 0127) on a small
//! house, without a display: `smoke_arch.py` runs twice and every file it
//! writes must come out with the same bytes; the house must pass the engine's
//! model gate, and the engine's bake must keep a chamfered box's custom
//! normals. Skips cleanly (exit 0) when Blender is absent.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use trino_asset_pipeline::topology::TopologyConfig;
use trino_asset_pipeline::{ModelOptions, bake_model};
use trino_core::Mesh;

pub fn run(root: &Path, blender: Option<PathBuf>, args: &[&str]) -> ExitCode {
    let (mut render, mut json) = (true, false);
    for a in args {
        match *a {
            "--no-render" => render = false,
            "--json" => json = true,
            _ => {
                eprintln!("xtask: usage: cargo xtask blender arch-smoke [--no-render] [--json]");
                return ExitCode::FAILURE;
            }
        }
    }
    let Some(blender) = blender else {
        if json {
            println!("{{\"ok\":true,\"skipped\":\"Blender not found\"}}");
        } else {
            println!(
                "[arch] Blender not found ($TRINO_BLENDER, PATH, ~/.local/opt/blender*) — skipped"
            );
        }
        return ExitCode::SUCCESS;
    };
    match smoke(root, &blender, render) {
        Ok(report) => {
            let ok = report.failed.is_empty();
            if json {
                println!(
                    "{}",
                    serde_json::json!({
                        "ok": ok,
                        "failed": report.failed,
                        "gates": report.gates,
                        "same_bytes": report.same,
                        "models": report.models,
                        "out": report.out,
                    })
                );
            } else {
                for (name, gate) in &report.gates {
                    let mark = if gate["ok"].as_bool() == Some(true) {
                        "ok  "
                    } else {
                        "FAIL"
                    };
                    println!("[arch] {mark} {name}: {}", gate["detail"]);
                }
                println!("[arch] same bytes twice: {}", report.same.join(", "));
                for (name, line) in &report.models {
                    println!("[arch] {name}: {line}");
                }
                if ok {
                    println!("[arch] PASS — {}", report.out);
                } else {
                    eprintln!("[arch] FAIL: {:?}", report.failed);
                }
            }
            if ok {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            if json {
                println!("{}", serde_json::json!({ "ok": false, "error": e }));
            } else {
                eprintln!("[arch] error: {e}");
            }
            ExitCode::FAILURE
        }
    }
}

struct SmokeReport {
    gates: serde_json::Map<String, serde_json::Value>,
    same: Vec<String>,
    models: std::collections::BTreeMap<String, String>,
    failed: Vec<String>,
    out: String,
}

fn smoke(root: &Path, blender: &Path, render: bool) -> Result<SmokeReport, String> {
    let out = root.join("target/blender_arch");
    let runs = [out.join("a"), out.join("b")];
    let mut children = Vec::new();
    for dir in &runs {
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let mut command = Command::new(blender);
        command
            .args(["--background", "--factory-startup", "--python"])
            .arg(root.join("tools/blender/smoke_arch.py"))
            .arg("--")
            .arg(dir)
            .current_dir(root)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if !render {
            command.arg("--no-render");
        }
        children.push(
            command
                .spawn()
                .map_err(|e| format!("failed to run {}: {e}", blender.display()))?,
        );
    }
    let outputs: Vec<_> = std::thread::scope(|scope| {
        let waits: Vec<_> = children
            .into_iter()
            .map(|c| scope.spawn(move || c.wait_with_output()))
            .collect();
        waits
            .into_iter()
            .map(|w| w.join().expect("waiting for Blender"))
            .collect()
    });
    let mut report = SmokeReport {
        gates: Default::default(),
        same: Vec::new(),
        models: Default::default(),
        failed: Vec::new(),
        out: runs[0].display().to_string(),
    };
    for (i, output) in outputs.into_iter().enumerate() {
        let output = output.map_err(|e| format!("Blender: {e}"))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let line = stdout
            .lines()
            .find_map(|l| l.strip_prefix("TRINO_BLENDER_SMOKE "))
            .ok_or_else(|| {
                format!(
                    "run {i}: no report — Blender output:\n{stdout}\n{}",
                    String::from_utf8_lossy(&output.stderr)
                )
            })?;
        let value: serde_json::Value =
            serde_json::from_str(line).map_err(|e| format!("run {i}: bad report ({e})"))?;
        if value["ok"].as_bool() != Some(true) {
            for name in value["failed"].as_array().into_iter().flatten() {
                report.failed.push(format!("run {i}: {name}"));
            }
            if let Some(e) = value["error"].as_str() {
                eprintln!("[arch] run {i}:\n{e}");
            }
        }
        if i == 0
            && let Some(gates) = value["gates"].as_object()
        {
            report.gates = gates.clone();
        }
    }
    if !report.failed.is_empty() {
        return Ok(report);
    }
    compare(&runs[0], &runs[1], &mut report)?;
    for name in ["house.glb", "house_n64.glb"] {
        let path = runs[0].join(name);
        let model = crate::model::inspect_with_topology(
            &path,
            &ModelOptions::default(),
            &TopologyConfig::default(),
            false,
            false,
        )?;
        report.models.insert(
            name.into(),
            format!(
                "{} triangles, {} vertices, {} error(s), {} warning(s)",
                model.tris,
                model.verts,
                model.errors.len(),
                model.warnings.len()
            ),
        );
        report
            .failed
            .extend(model.errors.iter().map(|e| format!("{name}: {e}")));
    }
    // The chamfered box's custom normals are the faces' own: the bake keeps
    // them, and Blender's plain smooth ones (the other box) are not.
    let soft = axis_normals(&runs[0].join("soft_box.glb"))?;
    let plain = axis_normals(&runs[0].join("plain_box.glb"))?;
    report.models.insert(
        "custom normals".into(),
        format!(
            "{}/{} baked vertex normals of the soft box are a face's; {}/{} of the smooth one",
            soft.0, soft.1, plain.0, plain.1
        ),
    );
    if soft.0 != soft.1 || plain.0 != 0 {
        report
            .failed
            .push("the engine's bake lost the custom normals".into());
    }
    kit_parts(root, &runs[0], &mut report)?;
    Ok(report)
}

/// The walls the run aged are parts of a kit (issue #371): `kit check` joins
/// the pair aged with its borders locked and refuses the one aged with nothing
/// locked. The project around them is the test's (`xtask/tests/kit.rs`).
fn kit_parts(root: &Path, run: &Path, report: &mut SmokeReport) -> Result<(), String> {
    let from = root.join("xtask/tests/data/kit_aged");
    let project = run.join("kit_project");
    for file in files(&from)? {
        let to = project.join(&file);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        // (This run's export in place of the committed one.)
        let fresh = file.extension().is_some_and(|e| e == "glb");
        let source = match file.file_name().filter(|_| fresh) {
            Some(name) => run.join(name),
            None => from.join(&file),
        };
        std::fs::copy(&source, &to).map_err(|e| format!("{}: {e}", source.display()))?;
    }
    let joined = crate::kit::errors_of(&project, "aged")?;
    let open = crate::kit::errors_of(&project, "open")?;
    // (Bent off the socket's plane, the ends reach into each other.)
    let refused = open
        .iter()
        .any(|m| m.contains("where `wall.side` meets `wall.side`"));
    report.models.insert(
        "aged kit parts".into(),
        format!(
            "kit check: {} error(s) with borders locked, {} with nothing locked",
            joined.len(),
            open.len()
        ),
    );
    report
        .failed
        .extend(joined.iter().map(|m| format!("aged kit parts: {m}")));
    if !refused {
        report
            .failed
            .push("`kit check` joins the walls aged with nothing locked".into());
    }
    Ok(())
}

/// Every file of run `a` has the same bytes in run `b`.
fn compare(a: &Path, b: &Path, report: &mut SmokeReport) -> Result<(), String> {
    let (in_a, in_b) = (files(a)?, files(b)?);
    for name in in_a.union(&in_b) {
        let read = |dir: &Path| std::fs::read(dir.join(name)).ok();
        let label = name.to_string_lossy().replace('\\', "/");
        match (read(a), read(b)) {
            (Some(x), Some(y)) if x == y => report.same.push(label),
            _ => report
                .failed
                .push(format!("{label} differs between two runs")),
        }
    }
    for glb in ["house.glb", "house_n64.glb"] {
        if !report.same.iter().any(|n| n == glb) {
            report
                .failed
                .push(format!("{glb} was not written the same twice"));
        }
    }
    Ok(())
}

/// The files under `dir`, relative to it.
fn files(dir: &Path) -> Result<BTreeSet<PathBuf>, String> {
    let mut found = BTreeSet::new();
    let mut open = vec![PathBuf::new()];
    while let Some(rel) = open.pop() {
        let here = dir.join(&rel);
        let entries = std::fs::read_dir(&here).map_err(|e| format!("{}: {e}", here.display()))?;
        for entry in entries {
            let entry = entry.map_err(|e| format!("{}: {e}", here.display()))?;
            let name = rel.join(entry.file_name());
            if entry.path().is_dir() {
                open.push(name);
            } else {
                found.insert(name);
            }
        }
    }
    Ok(found)
}

/// How many of a baked model's vertex normals point along an axis, and of how many.
fn axis_normals(path: &Path) -> Result<(usize, usize), String> {
    let blob = bake_model(path, &ModelOptions::default())?;
    let mesh = Mesh::from_tmdl(&blob).map_err(|e| format!("{}: {e:?}", path.display()))?;
    let axis = (0..mesh.vertex_count)
        .filter(|&i| {
            let n = mesh.normal(i);
            n.x.abs().max(n.y.abs()).max(n.z.abs()) > 0.999
        })
        .count();
    Ok((axis, mesh.vertex_count))
}
