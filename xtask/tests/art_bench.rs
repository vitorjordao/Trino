//! Tests for the art bench tooling (`tools/art-bench/`, GitHub issue #404):
//!
//! 1. `all_eight_briefs_and_arms_are_well_formed`: validates the committed
//!    briefs, `arms.json`, scripts and `README.md` directly in Rust (runs even
//!    when Python is absent).
//! 2. `art_bench_python_suite_passes`: runs `tools/art-bench/test_bench.py`
//!    (fake agent writing a cube `.glb` through `setup -> run -> score -> page
//!    -> votes -> table`), skipping cleanly when `python3` is absent.

use std::path::PathBuf;
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

const EXPECTED_BRIEFS: [&str; 8] = [
    "hand_forearm",
    "head",
    "boot",
    "short_hair",
    "coat",
    "dog_n64",
    "lantern",
    "person_n64",
];

fn find_python3() -> Option<String> {
    let candidates: &[&str] = if cfg!(windows) {
        &["python3", "python"]
    } else {
        &["python3"]
    };
    for &exe in candidates {
        let ok = Command::new(exe)
            .args([
                "-c",
                "import sys; raise SystemExit(0 if sys.version_info >= (3, 9) else 1)",
            ])
            .output()
            .is_ok_and(|o| o.status.success());
        if ok {
            return Some(exe.to_string());
        }
    }
    None
}

#[test]
fn all_eight_briefs_and_arms_are_well_formed() {
    let bench = root().join("tools/art-bench");
    for required in [
        "bench.py",
        "render_fixed.py",
        "prep_given.py",
        "test_bench.py",
        "arms.json",
        "README.md",
    ] {
        let path = bench.join(required);
        assert!(path.is_file(), "missing {}", path.display());
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert!(
            !bytes.windows(2).any(|w| w == b"\r\n"),
            "{} must use LF line endings",
            path.display()
        );
    }

    let arms_src = std::fs::read_to_string(bench.join("arms.json")).expect("read arms.json");
    for arm in ["\"with_skill\"", "\"without_skill\"", "\"no_loop_rule\""] {
        assert!(arms_src.contains(arm), "arms.json missing {arm}");
    }

    for brief in EXPECTED_BRIEFS {
        let bdir = bench.join("briefs").join(brief);
        let jpath = bdir.join("brief.json");
        let mpath = bdir.join("brief.md");
        assert!(jpath.is_file(), "missing {}", jpath.display());
        assert!(mpath.is_file(), "missing {}", mpath.display());

        let jsrc = std::fs::read_to_string(&jpath).expect("read brief.json");
        let msrc = std::fs::read_to_string(&mpath).expect("read brief.md");
        assert!(
            !jsrc.contains("\r\n") && !msrc.contains("\r\n"),
            "{brief}: files must use LF line endings"
        );
        assert!(
            jsrc.contains(&format!("\"name\": \"{brief}\"")),
            "{brief}: brief.json name mismatch"
        );
        assert!(
            jsrc.contains("\"out/model.blend\"") && jsrc.contains("\"out/model.glb\""),
            "{brief}: brief.json must declare out/model.blend and out/model.glb"
        );
        assert!(
            msrc.contains("out/model.blend") && msrc.contains("out/model.glb"),
            "{brief}: brief.md must name out/model.blend and out/model.glb"
        );
    }
}

#[test]
fn art_bench_python_suite_passes() {
    let Some(py) = find_python3() else {
        eprintln!("skipped: python3 (>= 3.9) not found");
        return;
    };
    let script = root().join("tools/art-bench/test_bench.py");
    let out = Command::new(&py)
        .arg(&script)
        .arg("-v")
        .current_dir(root())
        .output()
        .unwrap_or_else(|e| panic!("failed to run {py} {}: {e}", script.display()));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "art-bench Python tests failed (exit {:?}):\nstdout:\n{stdout}\nstderr:\n{stderr}",
        out.status.code()
    );
}
