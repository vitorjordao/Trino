//! `cargo xtask install | update | uninstall` through the real binary,
//! offline: a bare repository as the "remote", `TRINO_INSTALL_ROOT` as the
//! install's root, `--no-build` (the build itself is covered by
//! `crates/install/tests/install.rs`).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// A scratch folder under target/test-projects (never the system temp dir).
fn scratch(name: &str) -> PathBuf {
    let d = root()
        .join("target/test-projects")
        .join(format!("install-cli-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    // Absolute, not canonical: Windows' canonical paths start with `\\?\`,
    // and git reads a remote spelled that way as a host name.
    std::path::absolute(&d).unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .env("GIT_AUTHOR_DATE", "2026-02-01T12:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-02-01T12:00:00Z")
        .output()
        .expect("spawn git");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn xtask(install_root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(args)
        .current_dir(root())
        .env("TRINO_INSTALL_ROOT", install_root)
        .env_remove("TRINO_PROJECT")
        .output()
        .expect("spawn xtask")
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// Success, and stdout is exactly one JSON value.
fn json(o: &Output) -> serde_json::Value {
    assert!(o.status.success(), "{}", text(&o.stderr));
    serde_json::from_slice(&o.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}\n{}", text(&o.stdout), text(&o.stderr)))
}

#[test]
fn install_status_update_and_uninstall() {
    let d = scratch("flow");
    let (bare, work, home) = (d.join("remote.git"), d.join("work"), d.join("home"));
    std::fs::create_dir_all(&bare).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    git(&bare, &["init", "--bare", "-b", "main"]);
    git(&work, &["init", "-b", "main"]);
    git(&work, &["remote", "add", "origin", bare.to_str().unwrap()]);
    std::fs::write(work.join("README.md"), "fake engine\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-m", "initial"]);
    git(&work, &["push", "origin", "main"]);
    let first = git(&work, &["rev-parse", "HEAD"]);
    let from = bare.to_str().unwrap();

    // Nothing installed yet.
    let s = json(&xtask(&home, &["install", "status", "--json"]));
    assert_eq!(s["installed"], false);

    // Install: stdout is only the JSON, progress went to stderr.
    let o = xtask(&home, &["install", "--from", from, "--no-build", "--json"]);
    let i = json(&o);
    assert_eq!(i["installed"], true);
    assert_eq!(i["channel"], "main");
    assert_eq!(i["commit"], first.as_str());
    assert_eq!(i["built"], false);
    assert_eq!(i["editor_built"], false);
    let launcher = PathBuf::from(i["launcher"].as_str().unwrap());
    assert!(launcher.starts_with(&home) && launcher.is_file());
    assert!(text(&o.stderr).contains("cloning"), "{}", text(&o.stderr));

    let s = json(&xtask(&home, &["install", "status", "--json"]));
    assert_eq!(s["installed"], true);
    assert_eq!(s["head"], first.as_str());
    assert_eq!(s["dirty"], false);
    assert_eq!(s["subject"], "initial");

    let c = json(&xtask(&home, &["update", "--check", "--json"]));
    assert_eq!(c["state"], "up-to-date");
    assert_eq!(c["behind"], 0);
    assert_eq!(c["changes"].as_array().unwrap().len(), 0);

    // A new commit upstream: reported, listed, not applied by --check.
    std::fs::write(work.join("a.txt"), "two\n").unwrap();
    git(&work, &["add", "-A"]);
    git(&work, &["commit", "-m", "second"]);
    git(&work, &["push", "origin", "main"]);
    let second = git(&work, &["rev-parse", "HEAD"]);
    let c = json(&xtask(&home, &["update", "--check", "--json"]));
    assert_eq!(c["state"], "available");
    assert_eq!(c["behind"], 1);
    assert_eq!(c["latest"], second.as_str());
    assert_eq!(c["current"], first.as_str());
    assert_eq!(c["changes"][0]["subject"], "second");
    let s = json(&xtask(&home, &["install", "status", "--json"]));
    assert_eq!(
        s["head"],
        first.as_str(),
        "--check does not move the checkout"
    );

    let u = json(&xtask(&home, &["update", "--no-build", "--json"]));
    assert_eq!(u["changed"], true);
    assert_eq!(u["to"], second[..7]);
    assert_eq!(u["changes"][0]["subject"], "second");
    let s = json(&xtask(&home, &["install", "status", "--json"]));
    assert_eq!(s["head"], second.as_str());
    assert_eq!(s["commit"], second.as_str(), "the record follows");
    let u = json(&xtask(&home, &["update", "--no-build", "--json"]));
    assert_eq!(u["changed"], false);

    // Human output and the exit codes.
    let o = xtask(&home, &["update", "--check"]);
    assert!(o.status.success() && text(&o.stdout).contains("up to date"));
    let o = xtask(&home, &["install", "--bogus"]);
    assert!(!o.status.success());
    assert!(text(&o.stderr).contains("unexpected argument"));

    // Uninstall removes it all.
    let o = xtask(&home, &["uninstall"]);
    assert!(o.status.success(), "{}", text(&o.stderr));
    assert!(!launcher.exists());
    assert!(!PathBuf::from(i["engine"].as_str().unwrap()).exists());
    let s = json(&xtask(&home, &["install", "status", "--json"]));
    assert_eq!(s["installed"], false);
    let o = xtask(&home, &["update", "--check"]);
    assert!(!o.status.success(), "no install, no check");

    let _ = std::fs::remove_dir_all(&d);
}
