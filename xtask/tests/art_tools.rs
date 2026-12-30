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
    let results: Vec<(&str, Result<(Duration, String, String, bool), String>)> =
        std::thread::scope(|scope| {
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
