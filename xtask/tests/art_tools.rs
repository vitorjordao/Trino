//! Tests for Trino's character art Blender tools (issues #394, #397, #398):
//!
//! 1. `blender_tools_have_no_conflicting_top_level_names` (plain `#[test]`, no
//!    Blender): scans every shared tool file under `tools/blender/` and fails
//!    when two files define the same top-level name with different bodies
//!    (scripts `exec` several tools into one shared namespace).
//! 2. `art_tools_pass_in_blender` (`#[ignore = "needs Blender"]`): runs
//!    `tools/blender/test_art_tools.py` split over 4 Blender processes in
//!    parallel (`body`, `hair`, `cloth`, `face`), each bounded to 60 s, and
//!    skips cleanly when Blender is absent.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// Top-level names allowed to appear in more than one tool file with
/// different bodies (e.g. `REPO` set by the caller / module bootstrap).
/// `sheet`, `_draw_text` and `_FONT_5X7` were previously duplicated between
/// `qa_render.py` and `ref_tools.py` and have since been renamed apart.
const ALLOWED_DUPLICATES: &[&str] = &["REPO"];

/// Extract top-level `def name`, `class name`, and `NAME = ...` definitions at
/// column 0, mapping each name to its normalized body text.
fn top_level_defs(src: &str) -> BTreeMap<String, String> {
    let lines: Vec<&str> = src.lines().collect();
    let mut defs = BTreeMap::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some((name, is_block)) = parse_top_level_head(line) {
            let start = i;
            i += 1;
            if is_block {
                // Collect indented / blank / comment lines belonging to the block.
                while i < lines.len() {
                    let l = lines[i];
                    if l.is_empty()
                        || l.starts_with(' ')
                        || l.starts_with('\t')
                        || l.starts_with('#')
                    {
                        i += 1;
                    } else {
                        break;
                    }
                }
            } else {
                // Collect continuation lines if brackets/parens/braces remain open.
                let mut depth = bracket_delta(line);
                while depth > 0 && i < lines.len() {
                    depth += bracket_delta(lines[i]);
                    i += 1;
                }
            }
            let body = lines[start..i]
                .iter()
                .map(|l| l.trim_end())
                .collect::<Vec<_>>()
                .join("\n")
                .trim_end()
                .to_string();
            defs.insert(name, body);
        } else {
            i += 1;
        }
    }
    defs
}

fn parse_top_level_head(line: &str) -> Option<(String, bool)> {
    if line.is_empty()
        || line.starts_with(' ')
        || line.starts_with('\t')
        || line.starts_with('#')
        || line.starts_with('@')
    {
        return None;
    }
    for kw in ["def ", "class "] {
        if let Some(rest) = line.strip_prefix(kw) {
            let name: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                return Some((name, true));
            }
        }
    }
    // `NAME = ...` at column 0 (exclude `==`, `!=`, `<=`, `>=`, `+=`, etc.).
    let mut chars = line.char_indices().peekable();
    let first = chars.peek()?.1;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    let mut end = 0;
    for (idx, ch) in chars {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            end = idx + ch.len_utf8();
        } else {
            break;
        }
    }
    let name = &line[..end];
    if matches!(
        name,
        "if" | "for" | "while" | "try" | "with" | "import" | "from" | "return" | "assert" | "elif"
    ) {
        return None;
    }
    let after = line[end..].trim_start();
    if let Some(rest) = after.strip_prefix('=')
        && !rest.starts_with('=')
    {
        return Some((name.to_string(), false));
    }
    None
}

fn bracket_delta(line: &str) -> i32 {
    let mut delta = 0i32;
    let mut in_quote: Option<char> = None;
    let mut escaped = false;
    for ch in line.chars() {
        if escaped {
            escaped = false;
            continue;
        }
        if let Some(q) = in_quote {
            if ch == '\\' {
                escaped = true;
            } else if ch == q {
                in_quote = None;
            }
            continue;
        }
        match ch {
            '#' => break,
            '\'' | '"' => in_quote = Some(ch),
            '(' | '[' | '{' => delta += 1,
            ')' | ']' | '}' => delta -= 1,
            _ => {}
        }
    }
    delta
}

/// Find top-level name collisions across `(filename, source)` pairs whose
/// bodies differ and whose name is not in `allowed`.
fn find_name_conflicts(files: &[(String, String)], allowed: &[&str]) -> Vec<String> {
    let mut seen: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    for (file, src) in files {
        for (name, body) in top_level_defs(src) {
            if allowed.contains(&name.as_str()) {
                continue;
            }
            seen.entry(name).or_default().push((file.clone(), body));
        }
    }
    let mut conflicts = Vec::new();
    for (name, entries) in seen {
        if entries.len() < 2 {
            continue;
        }
        let first_body = &entries[0].1;
        if entries.iter().any(|(_, b)| b != first_body) {
            let names: Vec<&str> = entries.iter().map(|(f, _)| f.as_str()).collect();
            conflicts.push(format!(
                "`{name}` is defined with different bodies in {}",
                names.join(", ")
            ));
        }
    }
    conflicts
}

fn blender_tool_files() -> Vec<PathBuf> {
    let dir = root().join("tools/blender");
    let mut files: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read tools/blender")
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
                return false;
            };
            name.ends_with("_tools.py")
                || name.ends_with("_check.py")
                || matches!(
                    name,
                    "humanoid_clips.py" | "qa_render.py" | "trino_export.py"
                )
        })
        .collect();
    files.sort();
    files
}

#[test]
fn blender_tools_have_no_conflicting_top_level_names() {
    let paths = blender_tool_files();
    assert!(
        paths.len() >= 10,
        "expected >= 10 shared Blender tool files, found {}",
        paths.len()
    );
    let files: Vec<(String, String)> = paths
        .iter()
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            let src = std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            (name, src)
        })
        .collect();
    let conflicts = find_name_conflicts(&files, ALLOWED_DUPLICATES);
    assert!(
        conflicts.is_empty(),
        "conflicting top-level definitions across shared Blender tools:\n{}",
        conflicts.join("\n")
    );
}

#[test]
fn name_conflict_detector_catches_different_bodies_and_allows_identical_ones() {
    let good = vec![
        (
            "a_tools.py".into(),
            "M = 100.0\ndef helper(x):\n    return x\n".into(),
        ),
        (
            "b_tools.py".into(),
            "M = 100.0\ndef other(y):\n    return y\n".into(),
        ),
    ];
    assert!(find_name_conflicts(&good, ALLOWED_DUPLICATES).is_empty());

    let bad = vec![
        (
            "a_tools.py".into(),
            "def _regions(o):\n    return [1]\n".into(),
        ),
        (
            "b_tools.py".into(),
            "def _regions(o):\n    return [2]\n".into(),
        ),
    ];
    let found = find_name_conflicts(&bad, ALLOWED_DUPLICATES);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("_regions"), "{found:?}");

    let bad_const = vec![
        ("a_tools.py".into(), "LIMIT = 10\n".into()),
        ("b_tools.py".into(), "LIMIT = 20\n".into()),
    ];
    let found = find_name_conflicts(&bad_const, ALLOWED_DUPLICATES);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("LIMIT"), "{found:?}");
}

/// `$TRINO_BLENDER`, `PATH`, `~/.local/opt/blender*`: where `cargo xtask
/// blender` looks.
fn find_blender() -> Option<PathBuf> {
    let exe = format!("blender{}", std::env::consts::EXE_SUFFIX);
    let mut at: Vec<PathBuf> = std::env::var_os("TRINO_BLENDER")
        .map(PathBuf::from)
        .into_iter()
        .collect();
    if let Some(path) = std::env::var_os("PATH") {
        at.extend(std::env::split_paths(&path).map(|d| d.join(&exe)));
    }
    let dirs = |d: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(d)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .collect()
    };
    if let Some(home) = std::env::var_os("HOME") {
        for d in dirs(&Path::new(&home).join(".local/opt")) {
            if d.file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("blender"))
            {
                at.push(d.join(&exe));
                at.extend(dirs(&d).into_iter().map(|s| s.join(&exe)));
            }
        }
    }
    at.into_iter().find(|p| p.is_file())
}

const CASES: [&str; 4] = ["body", "hair", "cloth", "face"];
const CASE_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a script ran, its two outputs, and whether it passed.
type Ran = (Duration, String, String, bool);

#[test]
#[ignore = "needs Blender"]
fn art_tools_pass_in_blender() {
    let Some(blender) = find_blender() else {
        eprintln!("skipped: no Blender (set TRINO_BLENDER)");
        return;
    };
    let script = root().join("tools/blender/test_art_tools.py");
    let workdir = root();

    // Run the 4 cases across 4 Blender processes in parallel; each must finish within 60 s.
    let results: Vec<(&str, Result<Ran, String>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = CASES
            .iter()
            .map(|&case| {
                let blender = blender.clone();
                let script = script.clone();
                let workdir = workdir.clone();
                (
                    case,
                    scope.spawn(move || {
                        let started = Instant::now();
                        let mut child = Command::new(&blender)
                            .args(["--background", "--factory-startup", "--python"])
                            .arg(&script)
                            .arg("--")
                            .arg(case)
                            .current_dir(&workdir)
                            .stdout(Stdio::piped())
                            .stderr(Stdio::piped())
                            .spawn()
                            .map_err(|e| format!("spawn Blender: {e}"))?;
                        let status = loop {
                            if let Some(st) =
                                child.try_wait().map_err(|e| format!("wait Blender: {e}"))?
                            {
                                break st;
                            }
                            if started.elapsed() > CASE_TIMEOUT {
                                let _ = child.kill();
                                let _ = child.wait();
                                return Err(format!(
                                    "timed out after {} s",
                                    CASE_TIMEOUT.as_secs()
                                ));
                            }
                            std::thread::sleep(Duration::from_millis(50));
                        };
                        let out = child
                            .wait_with_output()
                            .map_err(|e| format!("read Blender output: {e}"))?;
                        Ok((
                            started.elapsed(),
                            String::from_utf8_lossy(&out.stdout).into_owned(),
                            String::from_utf8_lossy(&out.stderr).into_owned(),
                            status.success(),
                        ))
                    }),
                )
            })
            .collect();
        handles
            .into_iter()
            .map(|(case, h)| (case, h.join().expect("blender thread panicked")))
            .collect()
    });

    let mut failures = Vec::new();
    for (case, res) in results {
        match res {
            Err(err) => failures.push(format!("{case}: {err}")),
            Ok((elapsed, stdout, stderr, ok)) => {
                let prefix = format!("ART_TEST {case} ");
                let line = stdout.lines().find(|l| l.starts_with(&prefix));
                match line {
                    Some(l) => {
                        println!("[{:.1}s] {l}", elapsed.as_secs_f32());
                        if !l.starts_with(&format!("ART_TEST {case} ok")) || !ok {
                            failures.push(format!("{l}\n{stderr}"));
                        }
                    }
                    None => {
                        failures.push(format!(
                            "{case}: missing ART_TEST report (ok={ok}, {:.1}s)\nstdout:\n{stdout}\nstderr:\n{stderr}",
                            elapsed.as_secs_f32()
                        ));
                    }
                }
            }
        }
    }
    assert!(
        failures.is_empty(),
        "art tools failed:\n{}",
        failures.join("\n---\n")
    );
}

/// The proportions a person found wrong in the lamplighter: the nose, the
/// fingers and a lock that floated before the fringe.
#[test]
#[ignore = "needs Blender"]
fn the_lamplighters_nose_fingers_and_locks_keep_their_proportions() {
    let Some(blender) = find_blender() else {
        eprintln!("skipped: no Blender (set TRINO_BLENDER)");
        return;
    };
    let out = Command::new(blender)
        .args(["--background", "--factory-startup", "--python"])
        .arg(root().join("tools/blender/test_lamplighter_shape.py"))
        .output()
        .expect("run Blender");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("LAMPLIGHTER_SHAPE_PASS"),
        "{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Issue #394: verify every standalone part (`hand`, `arm`, `leg`, `foot`,
/// `torso`, `head`) and the whole body for all five `body_tools.BUILDS`
/// (`adult`, `slim`, `heroic`, `child`, `chibi`) across all three tiers
/// (`full`, `low`, `parts`):
/// - Blender `topo_check` with each tier's profile (`bends` / `rigid`),
/// - `model inspect --topology` on each exported `.glb`,
/// - `trino_asset_pipeline::bend::analyze` through `RomSpec::humanoid()` with
///   `rig_tools` weights (#395) and `humanoid_helpers` on `full`,
///
/// holding every limit tabulated in `docs/art/body/README.md`.
#[test]
#[ignore = "needs Blender"]
fn base_body_five_builds_hold_table_limits() {
    use trino_asset_pipeline::bend::{BendInput, BendMode, BendOptions, analyze};
    use trino_asset_pipeline::topology::{Profile, TopologyOptions, analyze as analyze_topology};
    use trino_asset_pipeline::{ModelOptions, Platform, SkinBudget, bake_model};
    use trino_core::Mesh;

    let Some(blender) = find_blender() else {
        eprintln!("skipped: no Blender (set TRINO_BLENDER)");
        return;
    };

    let tmp = tempfile::tempdir().unwrap();
    let py = r#"
import os, sys, json, bpy
repo, out_dir = sys.argv[-2], sys.argv[-1]
ns = {"__name__": "trino_tools", "REPO": repo}
for f in ("body_tools.py", "topo_check.py", "rig_tools.py", "cloth_tools.py", "trino_export.py"):
    exec(open(os.path.join(repo, "tools", "blender", f), encoding="utf-8").read(), ns)

def clear():
    for o in list(bpy.data.objects):
        bpy.data.objects.remove(o, do_unlink=True)
    for col in (bpy.data.meshes, bpy.data.armatures):
        for x in list(col):
            if x.users == 0:
                col.remove(x)

PART_JOINTS = {
    "hand": lambda J: {k: v for k, v in J.items() if k.startswith("left") and any(f in k for f in ("Thumb", "Index", "Middle", "Ring", "Little"))},
    "arm": lambda J: {k: v for k, v in J.items() if k in ("leftUpperArm", "leftLowerArm")},
    "leg": lambda J: {k: v for k, v in J.items() if k in ("leftUpperLeg", "leftLowerLeg")},
    "foot": lambda J: {k: v for k, v in J.items() if k in ("leftToes",)},
    "torso": lambda J: {k: v for k, v in J.items() if k in ("spine", "chest", "upperChest")},
    "head": lambda J: {k: v for k, v in J.items() if k in ("neck", "head", "jaw")},
}

def part_borders(pname, tier):
    b = ns["BORDERS"][tier]
    if pname == "hand": return {"palm_l": b["wrist"]}
    if pname == "arm": return {"shoulder_l": b["shoulder"], "wrist_l": b["wrist"]}
    if pname == "leg": return {"thigh_l": b["hip"], "ankle_l": b["ankle"]}
    if pname == "foot": return {"heel_l": b["ankle"]}
    if pname == "torso": return {"chest": b["neck"], "shoulder": [b["shoulder"], b["shoulder"]], "pelvis": [b["hip"], b["hip"]]}
    return {"neck": b["neck"]}

report = {"bodies": {}, "parts": {}, "rigid": {}}
for tier in ("full", "low"):
    min_loops = 3 if tier == "full" else 2
    for build in ns["BUILDS"]:
        clear()
        t = ns["proportions"](build)
        b = ns["body"](t, tier=tier)
        plan = {"loose_pieces": ["eyeball_l", "eyeball_r"] if tier == "full" else [], "min_joint_loops": min_loops}
        r = ns["topo_check"](b, profile="bends", plan=plan)
        report["bodies"][f"{build}_{tier}"] = {
            "tris": sum(len(p.vertices) - 2 for p in b.data.polygons),
            "errors": [[e["check"], e["region"]] for e in r["errors"]],
        }
        arm = ns["humanoid"](b, tier, helpers=(tier == "full"), name="rig")
        ns["export_glb"]([arm.name], os.path.join(out_dir, f"body_{build}_{tier}.glb"), animations=False)
        for pname in ("hand", "arm", "leg", "foot", "torso", "head"):
            clear()
            po = ns["part"](pname, t, tier=tier)
            J_all = json.loads(po["trino_joints"])
            p_plan = {
                "loose_pieces": ["eyeball_l", "eyeball_r"] if (tier == "full" and pname == "head") else [],
                "open_borders": part_borders(pname, tier),
                "joints": PART_JOINTS[pname](J_all),
                "min_joint_loops": min_loops,
            }
            pr = ns["topo_check"](po, profile="bends", plan=p_plan)
            # Single-side parts live on +X only; symmetry is checked on torso, head and full body.
            errs = [[e["check"], e["region"]] for e in pr["errors"]
                    if not (pname in ("hand", "arm", "leg", "foot") and e["check"] == "symmetry")]
            report["parts"][f"{build}_{tier}_{pname}"] = {
                "tris": sum(len(p.vertices) - 2 for p in po.data.polygons),
                "errors": errs,
            }
            ns["export_glb"]([po.name], os.path.join(out_dir, f"part_{build}_{tier}_{pname}.glb"), animations=False)

for build in ns["BUILDS"]:
    clear()
    t = ns["proportions"](build)
    ps = ns["body_parts"](t)
    errs = []
    tot_tris = 0
    for o in ps:
        tot_tris += sum(len(p.vertices) - 2 for p in o.data.polygons)
        r = ns["topo_check"](o, profile="rigid")
        for e in r["errors"]:
            errs.append([o.name, e["check"], e["message"]])
    report["rigid"][build] = {"pieces": len(ps), "tris": tot_tris, "errors": errs}
    joints = ns["body_quads"](t, "low")[1]
    arm = ns["humanoid"](joints, "parts", name="rig")
    ns["parts_rig"](ps, arm)
    for o in ps:
        o.parent = None
    merged = ns["joined"](ps, "body_parts", 1)
    for o in ps:
        bpy.data.objects.remove(o, do_unlink=True)
    merged.parent = arm
    merged.modifiers.new("Armature", "ARMATURE").object = arm
    ns["export_glb"]([arm.name], os.path.join(out_dir, f"body_{build}_parts.glb"), animations=False)

open(os.path.join(out_dir, "report.json"), "w", encoding="utf-8").write(json.dumps(report))
"#;
    let out = Command::new(&blender)
        .args([
            "--background",
            "--factory-startup",
            "--python-expr",
            py,
            "--",
        ])
        .arg(root())
        .arg(tmp.path())
        .output()
        .expect("spawn Blender");
    assert!(
        out.status.success(),
        "Blender export/topo_check failed:\n{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );

    let report: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(tmp.path().join("report.json")).unwrap())
            .unwrap();
    let builds = ["adult", "slim", "heroic", "child", "chibi"];

    // 1. Blender topo_check limits (docs/art/body/README.md).
    let body_known = |tier: &str, check: &str, region: &str| -> bool {
        if check == "density" {
            return true;
        }
        matches!(
            (tier, check, region),
            ("full", "poles_high_valence", "palm_l")
                | ("full", "poles_forbidden", "leftUpperLeg")
                | ("full", "joint_loops", "leftUpperArm" | "rightUpperArm")
                | ("low", "poles_forbidden", "leftUpperLeg")
                | ("low", "joint_loops", "leftToes" | "rightToes")
        )
    };
    for tier in ["full", "low"] {
        let want_tris = if tier == "full" { 6084 } else { 1104 };
        for b in builds {
            let entry = &report["bodies"][format!("{b}_{tier}")];
            assert_eq!(entry["tris"].as_u64(), Some(want_tris), "{b}/{tier} tris");
            for e in entry["errors"].as_array().unwrap() {
                let (chk, reg) = (e[0].as_str().unwrap(), e[1].as_str().unwrap());
                assert!(
                    body_known(tier, chk, reg),
                    "body {b}/{tier}: unexpected topo_check error ({chk}, {reg})"
                );
            }
        }
    }
    let part_known = |tier: &str, part: &str, check: &str, region: &str| -> bool {
        if check == "density" {
            return true;
        }
        matches!(
            (tier, part, check, region),
            (
                "full",
                "hand",
                "poles_ratio" | "poles_high_valence",
                "palm_l"
            ) | ("full", "arm", "joint_loops", "leftUpperArm")
                | ("full", "leg", "joint_loops", "leftUpperLeg")
                | ("low", "hand", "poles_ratio", "palm_l")
                | ("low", "leg", "joint_loops", "leftUpperLeg")
                | ("low", "foot", "joint_loops", "leftToes")
        )
    };
    for tier in ["full", "low"] {
        for b in builds {
            for part in ["hand", "arm", "leg", "foot", "torso", "head"] {
                let entry = &report["parts"][format!("{b}_{tier}_{part}")];
                for e in entry["errors"].as_array().unwrap() {
                    let (chk, reg) = (e[0].as_str().unwrap(), e[1].as_str().unwrap());
                    assert!(
                        part_known(tier, part, chk, reg),
                        "part {b}/{tier}/{part}: unexpected topo_check error ({chk}, {reg})"
                    );
                }
            }
        }
    }
    for b in builds {
        let entry = &report["rigid"][b];
        assert_eq!(entry["pieces"].as_u64(), Some(15));
        assert!(entry["tris"].as_u64().unwrap() <= 350);
        assert!(
            entry["errors"].as_array().unwrap().is_empty(),
            "N64 rigid parts {b}: {:?}",
            entry["errors"]
        );
    }

    // 2. Engine `model inspect --topology` across all 5 builds (whole body + parts).
    for (tier, profile) in [
        ("full", Profile::Bends),
        ("low", Profile::Bends),
        ("parts", Profile::Rigid),
    ] {
        for b in builds {
            let glb = tmp.path().join(format!("body_{b}_{tier}.glb"));
            let tmdl = bake_model(&glb, &ModelOptions::default()).unwrap();
            let mesh = Mesh::from_tmdl(&tmdl).unwrap();
            let to = TopologyOptions {
                profile: Some(profile),
                ..TopologyOptions::default()
            };
            let tr = analyze_topology(&mesh, &to);
            let checks: Vec<&str> = tr.findings.iter().map(|f| f.check.as_str()).collect();
            match tier {
                "low" | "parts" => {
                    assert!(checks.is_empty(), "body {b}/{tier}: {checks:?}");
                }
                "full" => {
                    let islands = checks.iter().filter(|&&c| c == "islands").count();
                    let slivers = checks.iter().filter(|&&c| c == "slivers").count();
                    let max_slivers = if b == "chibi" { 4 } else { 2 };
                    assert!(
                        islands == 2
                            && slivers <= max_slivers
                            && checks.iter().all(|&c| matches!(c, "islands" | "slivers")),
                        "body {b}/full topology findings: {checks:?}"
                    );
                }
                _ => unreachable!(),
            }
        }
    }
    for tier in ["full", "low"] {
        for b in builds {
            for (part, want_open) in [
                ("hand", 1usize),
                ("arm", 2),
                ("leg", 2),
                ("foot", 1),
                ("torso", 5),
                ("head", 1),
            ] {
                let glb = tmp.path().join(format!("part_{b}_{tier}_{part}.glb"));
                let tmdl = bake_model(&glb, &ModelOptions::default()).unwrap();
                let mesh = Mesh::from_tmdl(&tmdl).unwrap();
                let to = TopologyOptions {
                    profile: Some(Profile::Bends),
                    ..TopologyOptions::default()
                };
                let tr = analyze_topology(&mesh, &to);
                let checks: Vec<&str> = tr.findings.iter().map(|f| f.check.as_str()).collect();
                let open = checks.iter().filter(|&&c| c == "open-borders").count();
                let islands = checks.iter().filter(|&&c| c == "islands").count();
                let slivers = checks.iter().filter(|&&c| c == "slivers").count();
                let want_islands = if tier == "full" && part == "head" {
                    2
                } else {
                    0
                };
                let max_slivers = if tier == "full" && part == "head" {
                    2
                } else if tier == "full" && part == "foot" && b == "chibi" {
                    1
                } else {
                    0
                };
                assert!(
                    open == want_open
                        && islands == want_islands
                        && slivers <= max_slivers
                        && checks
                            .iter()
                            .all(|&c| matches!(c, "open-borders" | "islands" | "slivers")),
                    "part {b}/{tier}/{part} topology findings: {checks:?}"
                );
            }
        }
    }

    // 3. `model bend --range` across all 5 builds and all 3 tiers (with #395 weights).
    for (tier, platform, smooth, weights, helpers) in [
        ("full", Platform::Pc, true, 4usize, true),
        ("low", Platform::N3ds, true, 2usize, false),
        ("parts", Platform::N64, false, 1usize, false),
    ] {
        for b in builds {
            let glb = tmp.path().join(format!("body_{b}_{tier}.glb"));
            let mopts = ModelOptions {
                smooth,
                weights,
                mirror_x: true,
                humanoid_helpers: helpers,
                bake_helpers: helpers,
                budget: SkinBudget::of(platform),
                ..ModelOptions::default()
            };
            let input = BendInput::bake(&glb, &mopts).unwrap();
            let bopts = BendOptions {
                mode: BendMode::RangeOnly,
                ..BendOptions::default()
            };
            let rep = analyze(&input, &bopts).unwrap();
            let min_w = rep
                .joints
                .iter()
                .filter_map(|j| j.width_ratio)
                .fold(1.0f32, f32::min);
            let min_a = rep
                .joints
                .iter()
                .filter_map(|j| j.area_ratio)
                .fold(1.0f32, f32::min);
            let max_flip = rep.joints.iter().map(|j| j.flipped_tris).max().unwrap_or(0);
            let max_bad = rep.joints.iter().map(|j| j.bad_tris).max().unwrap_or(0);
            let max_tear = rep.joints.iter().map(|j| j.tear).fold(0.0f32, f32::max);
            println!(
                "BODY_BEND {b:<6} {tier:<5} ({}): ok={} min_w={min_w:.3} min_a={min_a:.3} flip={max_flip} bad={max_bad} tear={:.1}mm",
                platform.key(),
                rep.ok,
                max_tear * 1000.0
            );
            assert!(max_tear <= 0.001, "{b}/{tier}: tear {max_tear}");
            match tier {
                "parts" => {
                    assert!(
                        rep.ok && max_flip == 0 && max_bad == 0 && min_w >= 0.99,
                        "{b}/parts failed bend: {}",
                        rep.text()
                    );
                }
                "low" => {
                    let bad_cap = if b == "chibi" { 8 } else { 4 };
                    assert!(
                        min_w >= 0.50 && min_a >= 0.37 && max_flip <= 6 && max_bad <= bad_cap,
                        "{b}/low exceeded table limits: w={min_w:.3} a={min_a:.3} flip={max_flip} bad={max_bad}"
                    );
                }
                "full" => {
                    assert!(
                        min_w >= 0.34 && min_a >= 0.32 && max_flip <= 62 && max_bad <= 12,
                        "{b}/full exceeded table limits: w={min_w:.3} a={min_a:.3} flip={max_flip} bad={max_bad}"
                    );
                }
                _ => unreachable!(),
            }
        }
    }
}

/// Issue #398: every public helper in `hair_tools.py` and `cloth_tools.py` has
/// a runnable Python example in `.agents/skills/character-art/SKILL.md`, and
/// each block runs verbatim in Blender with no modifications.
#[test]
#[ignore = "needs Blender"]
fn character_art_skill_hair_and_cloth_examples_run_as_written() {
    let Some(blender) = find_blender() else {
        eprintln!("skipped: no Blender (set TRINO_BLENDER)");
        return;
    };
    let skill_path = root().join(".agents/skills/character-art/SKILL.md");
    let skill = std::fs::read_to_string(&skill_path).expect("read character-art SKILL.md");

    // Extract python blocks under `## Hair` and `## Clothes`.
    let mut blocks: Vec<(String, String)> = Vec::new();
    let mut section = "";
    let mut in_py = false;
    let mut cur = String::new();
    for line in skill.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            section = if h.starts_with("Hair") {
                "hair"
            } else if h.starts_with("Clothes") {
                "cloth"
            } else {
                ""
            };
        }
        if section.is_empty() {
            continue;
        }
        if !in_py && line.trim() == "```python" {
            in_py = true;
            cur.clear();
            continue;
        }
        if in_py {
            if line.trim() == "```" {
                in_py = false;
                blocks.push((section.to_string(), std::mem::take(&mut cur)));
            } else {
                cur.push_str(line);
                cur.push('\n');
            }
        }
    }
    assert!(
        blocks.len() >= 4,
        "expected >= 4 runnable python blocks under Hair/Clothes, found {}",
        blocks.len()
    );

    // Every public `def name(` in hair_tools.py and cloth_tools.py must appear in a block.
    let combined: String = blocks.iter().map(|(_, b)| b.as_str()).collect();
    for file in ["hair_tools.py", "cloth_tools.py"] {
        let src = std::fs::read_to_string(root().join("tools/blender").join(file)).unwrap();
        for line in src.lines() {
            if let Some(rest) = line.strip_prefix("def ") {
                let name: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if !name.is_empty() && !name.starts_with('_') {
                    assert!(
                        combined.contains(&format!("[\"{name}\"](")),
                        "{file}: public helper `{name}` missing from runnable SKILL.md examples"
                    );
                }
            }
        }
    }

    // Run every block verbatim in Blender in a fresh scene.
    for (idx, (sec, code)) in blocks.iter().enumerate() {
        let runner = format!(
            "import bpy\nfor o in list(bpy.data.objects): bpy.data.objects.remove(o, do_unlink=True)\n{code}\nprint('SKILL_EXAMPLE_OK {sec} {idx}')\n"
        );
        let out = Command::new(&blender)
            .args([
                "--background",
                "--factory-startup",
                "--python-expr",
                &runner,
            ])
            .current_dir(root())
            .output()
            .expect("spawn Blender");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && stdout.contains(&format!("SKILL_EXAMPLE_OK {sec} {idx}")),
            "SKILL.md {sec} block #{idx} failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
        );
    }
}

/// Issue #364: the skill's `review.py` takes any exported model and writes the
/// review's pictures, the overlay on its two drawings among them.
#[test]
#[ignore = "needs Blender"]
fn the_skills_review_draws_any_glb_over_its_drawings() {
    let Some(blender) = find_blender() else {
        eprintln!("skipped: no Blender (set TRINO_BLENDER)");
        return;
    };
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    // White paper, and a dark square of 1 m at 80 px a metre.
    let mut paper = vec![255u8; 200 * 160 * 4];
    for y in 40..120 {
        for x in 60..140 {
            paper[(y * 200 + x) * 4..][..3].copy_from_slice(&[60, 40, 30]);
        }
    }
    let drawing = dir.join("drawing.png");
    trino_runner_pc::write_png(&drawing, 200, 160, &paper).unwrap();
    let out = dir.join("review");
    let run = Command::new(blender)
        .args(["-b", "--factory-startup", "--python-exit-code", "1", "-P"])
        .arg(root().join(".agents/skills/environment-art/references/review.py"))
        .arg("--")
        .arg(root())
        .arg(root().join("assets/shared/models/cube.glb"))
        .arg(&out)
        .args(["--px-per-m", "80", "--front"])
        .arg(&drawing)
        .arg("--side")
        .arg(&drawing)
        .output()
        .expect("run Blender");
    let said = String::from_utf8_lossy(&run.stdout);
    assert!(
        run.status.success() && said.contains("REVIEW model"),
        "{said}\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    for picture in ["silhouette.png", "orient.png", "overlay.png"] {
        assert!(out.join(picture).is_file(), "no {picture}\n{said}");
    }
    // The two drawings side by side, each at its own size.
    let png = std::fs::read(out.join("overlay.png")).unwrap();
    let side = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    assert_eq!((side(16), side(20)), (400, 160));
}
