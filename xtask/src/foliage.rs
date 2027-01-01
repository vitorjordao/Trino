//! `cargo xtask foliage check [file.foliage.ron ..] [--json]` (issue #374,
//! ADR 0130): every rules file (default: all of `assets/foliage/`) parses, is
//! in range and names models the manifest declares. Non-zero exit on a
//! problem.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::json;
use trino_scene::foliage::{FOLIAGE_DIR, FOLIAGE_SUFFIX, FoliageRules, Problem};

const USAGE: &str = "xtask: usage: cargo xtask foliage check [file.foliage.ron ...] [--json]";

pub fn run(root: &Path, args: &[&str]) -> ExitCode {
    let ["check", rest @ ..] = args else {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    };
    let json = rest.contains(&"--json");
    let files: Vec<PathBuf> = rest
        .iter()
        .filter(|a| **a != "--json")
        .map(|a| root.join(a))
        .collect();
    let files = if files.is_empty() {
        rules_files(root)
    } else {
        files
    };
    let manifest = trino_asset_pipeline::Manifest::load(&root.join("assets/manifest.toml"));
    let manifest = match manifest {
        Ok(m) => m,
        Err(e) => {
            eprintln!("xtask: {e}");
            return ExitCode::FAILURE;
        }
    };
    let has = |model: &str| {
        model
            .strip_prefix("models/")
            .is_some_and(|name| manifest.models.contains_key(name))
    };
    let checked: Vec<(String, Vec<Problem>)> = files
        .iter()
        .map(|path| {
            let shown = path.strip_prefix(root).unwrap_or(path);
            let shown = shown.to_string_lossy().replace('\\', "/");
            (shown, check(path, has))
        })
        .collect();
    let failed = checked.iter().any(|(_, p)| !p.is_empty());
    if json {
        let files: Vec<_> = checked
            .iter()
            .map(|(file, problems)| json!({ "file": file, "problems": problems }))
            .collect();
        println!("{}", json!({ "ok": !failed, "files": files }));
    } else {
        for (file, problems) in &checked {
            if problems.is_empty() {
                println!("{file}: ok");
            }
            for p in problems {
                println!("{file}: {p}");
            }
        }
        if checked.is_empty() {
            println!("no rules files in {FOLIAGE_DIR}/");
        }
    }
    if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

/// The project's rules files, sorted.
fn rules_files(root: &Path) -> Vec<PathBuf> {
    let Ok(dir) = std::fs::read_dir(root.join(FOLIAGE_DIR)) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = dir
        .filter_map(|e| Some(e.ok()?.path()))
        .filter(|p| p.to_string_lossy().ends_with(FOLIAGE_SUFFIX))
        .collect();
    files.sort();
    files
}

fn check(path: &Path, has: impl Fn(&str) -> bool) -> Vec<Problem> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            return vec![Problem {
                at: "file".to_string(),
                message: e.to_string(),
            }];
        }
    };
    match FoliageRules::from_ron(&text) {
        Ok(rules) => rules.missing_models(has),
        Err(problems) => problems,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_names_the_file_and_what_is_wrong() {
        let dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/test-projects/foliage-check");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("lawn.foliage.ron");
        let problems = |text: &str| {
            std::fs::write(&file, text).unwrap();
            check(&file, |m| m == "models/grass")
        };
        assert_eq!(
            problems(r#"(species: [(model: "models/grass", per_m2: 2.0)])"#),
            []
        );
        let p = problems(r#"(species: [(model: "models/moss", per_m2: 2.0)])"#);
        assert_eq!(p[0].at, "species[0].model", "{p:?}");
        assert!(p[0].message.contains("models/moss"), "{p:?}");
        assert_eq!(problems("(species: [").len(), 1);
        assert_eq!(check(&dir.join("none.foliage.ron"), |_| true)[0].at, "file");
    }

    /// The engine's own rules files pass.
    #[test]
    fn the_engines_rules_files_pass() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let files = rules_files(&root);
        assert!(!files.is_empty());
        assert_eq!(run(&root, &["check"]), ExitCode::SUCCESS);
    }
}
