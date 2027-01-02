//! Enforces the engine's inviolable dependency direction:
//!
//! - `trino-core` has ZERO dependencies (dev-dependencies allowed).
//! - `trino-game-api` depends only on `trino-core`.
//! - `trino-platform-*` may use external crates (wgpu, libdragon FFI, ...)
//!   but among workspace crates may depend only on `trino-core` and the
//!   wgpu renderer the PC and Web backends share (`trino-render-wgpu`),
//!   which itself depends only on `trino-core`.
//! - Game crates (`trino-game*`, anything under `examples/`) depend only on
//!   `trino-core` and `trino-game-api` — no external crates, so games stay
//!   portable to all three consoles by construction.
//!
//! Runs as part of `cargo test --workspace`; CI fails if anyone bends the
//! architecture.

use std::collections::BTreeSet;
use std::process::Command;

fn workspace_metadata() -> serde_json::Value {
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .output()
        .expect("failed to run cargo metadata");
    assert!(
        out.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).expect("cargo metadata produced invalid JSON")
}

/// Names of normal (non-dev, non-build) dependencies of a package.
fn normal_deps(pkg: &serde_json::Value) -> BTreeSet<String> {
    pkg["dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["kind"].is_null()) // null = normal dependency
        .map(|d| d["name"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn dependency_direction_is_enforced() {
    let meta = workspace_metadata();
    let packages = meta["packages"].as_array().unwrap();
    let mut violations = Vec::new();

    for pkg in packages {
        let name = pkg["name"].as_str().unwrap();
        let manifest = pkg["manifest_path"].as_str().unwrap().replace('\\', "/");
        let deps = normal_deps(pkg);

        let check = |allowed: &[&str], rule: &str| -> Option<String> {
            let bad: Vec<&String> = deps
                .iter()
                .filter(|d| !allowed.contains(&d.as_str()))
                .collect();
            (!bad.is_empty()).then(|| format!("{name}: {rule}; forbidden deps: {bad:?}"))
        };

        let violation = if name == "trino-core" {
            check(&[], "trino-core must have zero dependencies")
        } else if name == "trino-game-api" {
            check(
                &["trino-core"],
                "trino-game-api may depend only on trino-core",
            )
        } else if name.starts_with("trino-platform-") || name == "trino-render-wgpu" {
            // External crates allowed; within the workspace only core, and
            // for the PC and Web backends the renderer they share.
            let allowed: &[&str] = if name == "trino-render-wgpu" {
                &["trino-core"]
            } else {
                &["trino-core", "trino-render-wgpu"]
            };
            let workspace_names: BTreeSet<&str> = packages
                .iter()
                .map(|p| p["name"].as_str().unwrap())
                .collect();
            let bad: Vec<&String> = deps
                .iter()
                .filter(|d| workspace_names.contains(d.as_str()) && !allowed.contains(&d.as_str()))
                .collect();
            (!bad.is_empty()).then(|| {
                format!(
                    "{name}: within the workspace it may depend only on {allowed:?}; found: {bad:?}"
                )
            })
        } else if name == "trino-net" {
            // Netplay (issue #67): ggrs and the transports, on the core's
            // contract only; hosts (runner-pc, apps, the editor) use it, the
            // platform crates and games never do.
            let workspace_names: BTreeSet<&str> = packages
                .iter()
                .map(|p| p["name"].as_str().unwrap())
                .collect();
            let bad: Vec<&String> = deps
                .iter()
                .filter(|d| workspace_names.contains(d.as_str()) && d.as_str() != "trino-core")
                .collect();
            (!bad.is_empty()).then(|| {
                format!(
                    "{name}: within the workspace it may depend only on trino-core; found: {bad:?}"
                )
            })
        } else if name.starts_with("trino-game") || manifest.contains("/examples/") {
            check(
                &["trino-core", "trino-game-api"],
                "game crates may depend only on trino-core and trino-game-api",
            )
        } else {
            None // apps/*, xtask, editor, asset-pipeline: unconstrained gluers
        };

        if let Some(v) = violation {
            violations.push(v);
        }
    }

    assert!(
        violations.is_empty(),
        "dependency direction violated:\n  {}",
        violations.join("\n  ")
    );
}

/// `cargo xtask scene export` writes a scene export again once it is stale, so
/// xtask's binary must build then: an example it links has no export, or is
/// linked without its default features, which hold them (issue #361).
#[test]
fn xtasks_binary_links_no_scene_export() {
    let meta = workspace_metadata();
    let packages = meta["packages"].as_array().unwrap();
    let xtask = packages.iter().find(|p| p["name"] == "xtask").unwrap();
    let examples = |p: &&serde_json::Value| {
        let manifest = p["manifest_path"].as_str().unwrap().replace('\\', "/");
        manifest.contains("/examples/")
    };
    for dep in xtask["dependencies"].as_array().unwrap() {
        let Some(pkg) = (packages.iter().filter(examples)).find(|p| p["name"] == dep["name"])
        else {
            continue;
        };
        // A dev-dependency is only in test builds.
        if !dep["kind"].is_null() {
            continue;
        }
        let bare =
            dep["uses_default_features"] == false && dep["features"] == serde_json::json!([]);
        let dir =
            std::path::Path::new(pkg["manifest_path"].as_str().unwrap()).with_file_name("src");
        assert!(
            bare || !has_scene_export(&dir),
            "xtask's [dependencies] link {}, which compiles a scene export in",
            dep["name"]
        );
    }
    // The guard sees the exports it is there for.
    let showcase =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/showcase/src");
    assert!(has_scene_export(&showcase));
}

fn has_scene_export(dir: &std::path::Path) -> bool {
    std::fs::read_dir(dir).unwrap().flatten().any(|entry| {
        let path = entry.path();
        if path.is_dir() {
            return has_scene_export(&path);
        }
        std::fs::read_to_string(&path)
            .is_ok_and(|text| text.starts_with("// @generated by trino-scene from scene "))
    })
}
