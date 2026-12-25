//! Path remapping for shipped binaries (issue #283): keep the build
//! machine's home, cargo, rustup, toolchain, engine and project folders out
//! of packaged PC executables and release WebAssembly modules, while
//! preserving every rustflag already configured by `.cargo/config.toml` or
//! the environment.
//!
//! Setting `RUSTFLAGS` wipes out `target.<triple>.rustflags` and
//! `build.rustflags` from `.cargo/config.toml` (such as a project's wasm
//! flags), and splits on whitespace (breaking paths with spaces or Windows
//! drive paths). Instead, [`apply`] resolves the rustflags Cargo would use
//! for `(cwd, triple)`, appends `--remap-path-prefix=<from>=<to>` ordered
//! shortest-first (rustc applies the last matching prefix), and passes the
//! combined list via `CARGO_ENCODED_RUSTFLAGS` (unit-separator `\x1f`
//! delimited).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Unit separator used by Cargo's `CARGO_ENCODED_RUSTFLAGS`.
const SEP: char = '\x1f';

/// One `--remap-path-prefix=<from>=<to>` rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Prefix {
    pub from: String,
    pub to: &'static str,
}

impl Prefix {
    fn flag(&self) -> String {
        format!("--remap-path-prefix={}={}", self.from, self.to)
    }
}

/// Apply path remapping for a packaged / release build on `triple`, keeping
/// every rustflag already in effect for `project_root`.
pub fn apply(cmd: &mut Command, project_root: &Path, engine_root: &Path, triple: &str) {
    let encoded = encoded_rustflags(project_root, engine_root, triple);
    cmd.env("CARGO_ENCODED_RUSTFLAGS", encoded)
        .env_remove("RUSTFLAGS");
}

/// The `CARGO_ENCODED_RUSTFLAGS` string for `(project_root, engine_root, triple)`.
fn encoded_rustflags(project_root: &Path, engine_root: &Path, triple: &str) -> String {
    let env = |k: &str| std::env::var_os(k);
    let sys = sysroot();
    let mut flags = existing_rustflags(project_root, triple, &env);
    let prefixes = prefixes_from(project_root, engine_root, sys.as_deref(), &env, true);
    flags.extend(prefixes.iter().map(Prefix::flag));
    encode(&flags)
}

/// Join rustflags with Cargo's `\x1f` separator.
fn encode(flags: &[String]) -> String {
    flags.join(&SEP.to_string())
}

/// The host target triple from `rustc -vV` (`host: <triple>`).
pub fn host_triple() -> String {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    if let Ok(out) = Command::new(rustc).arg("-vV").output()
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            if let Some(host) = line.strip_prefix("host:") {
                let host = host.trim();
                if !host.is_empty() {
                    return host.to_string();
                }
            }
        }
    }
    let arch = std::env::consts::ARCH;
    match std::env::consts::OS {
        "windows" => format!("{arch}-pc-windows-msvc"),
        "macos" => format!("{arch}-apple-darwin"),
        _ => format!("{arch}-unknown-linux-gnu"),
    }
}

/// The active toolchain's sysroot (`rustc --print sysroot`).
fn sysroot() -> Option<PathBuf> {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let out = Command::new(rustc)
        .args(["--print", "sysroot"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!s.is_empty()).then(|| PathBuf::from(s))
}

/// Normalize a path string for `--remap-path-prefix`: strip Windows verbatim
/// `\\?\` prefix and trailing separators, skipping empty or bare-root paths.
fn normalize_prefix(raw: &str) -> Option<String> {
    let s = raw.trim();
    let s = s.strip_prefix(r"\\?\").unwrap_or(s);
    let s = s.trim_end_matches(['/', '\\']);
    if s.is_empty() {
        return None;
    }
    // Never remap a bare Windows drive root like `C:`.
    let bytes = s.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }
    Some(s.to_string())
}

/// Join `child` onto `base`, keeping backslashes for Windows-style paths
/// even when tested on Unix.
fn join_path_str(base: &str, child: &str) -> String {
    let sep = if base.contains('\\') { '\\' } else { '/' };
    let base = base.trim_end_matches(['/', '\\']);
    format!("{base}{sep}{child}")
}

/// Collect `--remap-path-prefix` rules for cargo, rustup, the toolchain
/// sysroot, the engine and the project, ordered shortest-first so rustc's
/// last-match-wins rule picks the most specific prefix.
pub(crate) fn prefixes_from(
    project_root: &Path,
    engine_root: &Path,
    sysroot: Option<&Path>,
    env: &dyn Fn(&str) -> Option<OsString>,
    canonicalize: bool,
) -> Vec<Prefix> {
    let mut map: BTreeMap<String, &'static str> = BTreeMap::new();
    let mut insert = |raw: &str, to: &'static str| {
        let Some(norm) = normalize_prefix(raw) else {
            return;
        };
        map.insert(norm.clone(), to);
        if canonicalize
            && let Ok(canon) = std::fs::canonicalize(&norm)
            && let Some(canon) = normalize_prefix(&canon.to_string_lossy())
        {
            map.insert(canon, to);
        }
    };

    let get = |k: &str| {
        env(k)
            .map(|v| v.to_string_lossy().into_owned())
            .filter(|v| !v.is_empty())
    };

    // 1. User home (fallback so sibling path deps under home never leak it).
    let home = get("HOME").or_else(|| get("USERPROFILE"));
    if let Some(up) = get("USERPROFILE") {
        insert(&up, "home");
    }
    if let Some(h) = get("HOME") {
        insert(&h, "home");
    }

    // 2. Cargo home ($CARGO_HOME, else <home>/.cargo).
    if let Some(ch) = get("CARGO_HOME") {
        insert(&ch, "cargo");
    } else if let Some(h) = &home {
        insert(&join_path_str(h, ".cargo"), "cargo");
    }

    // 3. Rustup home ($RUSTUP_HOME, else <home>/.rustup).
    if let Some(rh) = get("RUSTUP_HOME") {
        insert(&rh, "rustup");
    } else if let Some(h) = &home {
        insert(&join_path_str(h, ".rustup"), "rustup");
    }

    // 4. Toolchain sysroot (`rustc --print sysroot`).
    if let Some(sys) = sysroot {
        insert(&sys.to_string_lossy(), "rustc");
    }

    // 5. Engine checkout (when outside the project, or overwritten by `.`
    //    below when equal).
    insert(&engine_root.to_string_lossy(), "trino");

    // 6. Project root (most specific: wins if equal to engine root).
    insert(&project_root.to_string_lossy(), ".");

    let mut out: Vec<Prefix> = map
        .into_iter()
        .map(|(from, to)| Prefix { from, to })
        .collect();
    // rustc applies the LAST matching `--remap-path-prefix`: shorter/outer
    // prefixes first, longer/inner prefixes last.
    out.sort_by(|a, b| a.from.len().cmp(&b.from.len()).then(a.from.cmp(&b.from)));
    out
}

/// Resolve the rustflags Cargo would pass for `(cwd, triple)` according to
/// Cargo's configuration precedence:
/// 1. `CARGO_ENCODED_RUSTFLAGS`
/// 2. `RUSTFLAGS`
/// 3. `target.<triple>.rustflags` + matching `target.<cfg>.rustflags` from
///    `$CARGO_HOME/config[.toml]` and ancestor `.cargo/config[.toml]` files,
///    plus `CARGO_TARGET_<TRIPLE>_RUSTFLAGS`
/// 4. `build.rustflags` from the same config files + `CARGO_BUILD_RUSTFLAGS`
///    (only when no target-specific rustflags were configured).
pub(crate) fn existing_rustflags(
    cwd: &Path,
    triple: &str,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Vec<String> {
    if let Some(encoded) = env("CARGO_ENCODED_RUSTFLAGS") {
        let s = encoded.to_string_lossy();
        if s.is_empty() {
            return Vec::new();
        }
        return s.split(SEP).map(String::from).collect();
    }
    if let Some(raw) = env("RUSTFLAGS") {
        return raw
            .to_string_lossy()
            .split_whitespace()
            .map(String::from)
            .collect();
    }

    let files = cargo_config_files(cwd, env);
    let mut target_flags = Vec::new();
    let mut has_target_flags = false;
    let mut build_flags = Vec::new();

    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let Ok(doc) = text.parse::<toml::Table>() else {
            continue;
        };
        if let Some(targets) = doc.get("target").and_then(toml::Value::as_table) {
            // Matching `cfg(...)` tables first, then the exact triple so
            // triple-specific flags win when two flags override each other.
            for (spec, table) in targets {
                if spec.starts_with("cfg(")
                    && cfg_matches(spec, triple)
                    && let Some(rf) = table.get("rustflags")
                {
                    has_target_flags = true;
                    push_rustflags_value(rf, &mut target_flags);
                }
            }
            if let Some(rf) = targets.get(triple).and_then(|t| t.get("rustflags")) {
                has_target_flags = true;
                push_rustflags_value(rf, &mut target_flags);
            }
        }
        if let Some(rf) = doc.get("build").and_then(|b| b.get("rustflags")) {
            push_rustflags_value(rf, &mut build_flags);
        }
    }

    let target_env = format!(
        "CARGO_TARGET_{}_RUSTFLAGS",
        triple
            .chars()
            .map(|c| match c {
                '-' | '.' => '_',
                c => c.to_ascii_uppercase(),
            })
            .collect::<String>()
    );
    if let Some(raw) = env(&target_env) {
        has_target_flags = true;
        target_flags.extend(raw.to_string_lossy().split_whitespace().map(String::from));
    }

    if has_target_flags {
        return target_flags;
    }

    if let Some(raw) = env("CARGO_BUILD_RUSTFLAGS") {
        build_flags.extend(raw.to_string_lossy().split_whitespace().map(String::from));
    }
    build_flags
}

fn push_rustflags_value(val: &toml::Value, out: &mut Vec<String>) {
    match val {
        toml::Value::Array(arr) => {
            for item in arr {
                if let Some(s) = item.as_str() {
                    out.push(s.to_string());
                }
            }
        }
        toml::Value::String(s) => {
            out.extend(s.split_whitespace().map(String::from));
        }
        _ => {}
    }
}

/// Config files Cargo reads for `cwd`, ordered lowest-precedence first
/// (`$CARGO_HOME`, then root-to-`cwd` `.cargo` directories), deduplicated.
fn cargo_config_files(cwd: &Path, env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let cargo_home = env("CARGO_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env("HOME")
                .or_else(|| env("USERPROFILE"))
                .filter(|v| !v.is_empty())
                .map(|h| PathBuf::from(h).join(".cargo"))
        });
    if let Some(ch) = cargo_home {
        dirs.push(ch);
    }
    let start = std::path::absolute(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let mut ancestors: Vec<PathBuf> = start.ancestors().map(|a| a.join(".cargo")).collect();
    ancestors.reverse();
    dirs.extend(ancestors);

    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut files = Vec::new();
    for dir in dirs {
        let key = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !seen.insert(key) {
            continue;
        }
        let toml_path = dir.join("config.toml");
        if toml_path.is_file() {
            files.push(toml_path);
        } else {
            let legacy = dir.join("config");
            if legacy.is_file() {
                files.push(legacy);
            }
        }
    }
    files
}

/// Evaluate a Cargo `[target.'cfg(...)']` expression against a target triple.
fn cfg_matches(spec: &str, triple: &str) -> bool {
    let Some(inner) = spec
        .trim()
        .strip_prefix("cfg(")
        .and_then(|s| s.strip_suffix(')'))
    else {
        return false;
    };
    let facts = TargetFacts::from_triple(triple);
    eval_cfg(inner.trim(), &facts)
}

struct TargetFacts<'a> {
    arch: &'a str,
    os: &'a str,
    env: &'a str,
    family: &'a str,
}

impl<'a> TargetFacts<'a> {
    fn from_triple(triple: &'a str) -> TargetFacts<'a> {
        let parts: Vec<&str> = triple.split('-').collect();
        let raw_arch = parts.first().copied().unwrap_or("");
        let arch = match raw_arch {
            "i386" | "i586" | "i686" => "x86",
            a if a.starts_with("arm") && !a.starts_with("arm64") => "arm",
            a if a.starts_with("aarch64") || a == "arm64" => "aarch64",
            a => a,
        };
        let raw_os = parts.get(2).copied().unwrap_or("");
        let os = match raw_os {
            "darwin" => "macos",
            o => o,
        };
        let env = parts.get(3).copied().unwrap_or("");
        let family = if arch == "wasm32" || arch == "wasm64" {
            "wasm"
        } else if os == "windows" {
            "windows"
        } else if matches!(
            os,
            "linux" | "macos" | "ios" | "freebsd" | "netbsd" | "openbsd" | "android"
        ) {
            "unix"
        } else {
            ""
        };
        TargetFacts {
            arch,
            os,
            env,
            family,
        }
    }
}

fn eval_cfg(expr: &str, facts: &TargetFacts<'_>) -> bool {
    let e = expr.trim();
    if let Some(rest) = e.strip_prefix("all(").and_then(|s| s.strip_suffix(')')) {
        return split_cfg_args(rest).into_iter().all(|a| eval_cfg(a, facts));
    }
    if let Some(rest) = e.strip_prefix("any(").and_then(|s| s.strip_suffix(')')) {
        return split_cfg_args(rest).into_iter().any(|a| eval_cfg(a, facts));
    }
    if let Some(rest) = e.strip_prefix("not(").and_then(|s| s.strip_suffix(')')) {
        return !eval_cfg(rest, facts);
    }
    if let Some((k, v)) = e.split_once('=') {
        let k = k.trim();
        let v = v.trim().trim_matches('"');
        return match k {
            "target_arch" => facts.arch == v,
            "target_os" => facts.os == v,
            "target_env" => facts.env == v,
            "target_family" => facts.family == v,
            _ => false,
        };
    }
    match e {
        "unix" => facts.family == "unix",
        "windows" => facts.family == "windows",
        "wasm" => facts.family == "wasm",
        _ => false,
    }
}

/// Split top-level comma-separated arguments inside `all(...)` / `any(...)`.
fn split_cfg_args(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut in_str = false;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '"' => in_str = !in_str,
            '(' if !in_str => depth += 1,
            ')' if !in_str => depth = depth.saturating_sub(1),
            ',' if !in_str && depth == 0 => {
                let part = s[start..i].trim();
                if !part.is_empty() {
                    out.push(part);
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    let tail = s[start..].trim();
    if !tail.is_empty() {
        out.push(tail);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_of(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let map: Vec<(String, OsString)> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), OsString::from(v)))
            .collect();
        move |k: &str| map.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone())
    }

    #[test]
    fn prefixes_cover_cargo_rustup_sysroot_engine_and_project_ordered_shortest_first() {
        let env = env_of(&[
            ("HOME", "/home/alice"),
            ("CARGO_HOME", "/home/alice/.cargo"),
            ("RUSTUP_HOME", "/home/alice/.rustup"),
        ]);
        let prefixes = prefixes_from(
            Path::new("/home/alice/my games/cool game"),
            Path::new("/home/alice/trino"),
            Some(Path::new(
                "/home/alice/.rustup/toolchains/stable-x86_64-unknown-linux-gnu",
            )),
            &env,
            false,
        );
        // Ordered shortest first so rustc's last-match-wins chooses the most specific.
        let lengths: Vec<usize> = prefixes.iter().map(|p| p.from.len()).collect();
        let mut sorted = lengths.clone();
        sorted.sort();
        assert_eq!(lengths, sorted, "{prefixes:?}");
        let find = |from: &str| prefixes.iter().find(|p| p.from == from).map(|p| p.to);
        assert_eq!(find("/home/alice"), Some("home"));
        assert_eq!(find("/home/alice/.cargo"), Some("cargo"));
        assert_eq!(find("/home/alice/.rustup"), Some("rustup"));
        assert_eq!(
            find("/home/alice/.rustup/toolchains/stable-x86_64-unknown-linux-gnu"),
            Some("rustc")
        );
        assert_eq!(find("/home/alice/trino"), Some("trino"));
        assert_eq!(find("/home/alice/my games/cool game"), Some("."));
        // Spaces survive intact in CARGO_ENCODED_RUSTFLAGS (unit-separator delimited).
        let flags: Vec<String> = prefixes.iter().map(Prefix::flag).collect();
        let encoded = encode(&flags);
        assert!(
            encoded
                .split(SEP)
                .any(|f| f == "--remap-path-prefix=/home/alice/my games/cool game=."),
            "{encoded:?}"
        );
    }

    #[test]
    fn windows_paths_and_spaces_are_handled_without_breaking_separators() {
        let env = env_of(&[("USERPROFILE", r"C:\Users\Jane Doe\")]);
        let prefixes = prefixes_from(
            Path::new(r"C:\Users\Jane Doe\My Projects\Space Game\"),
            Path::new(r"D:\Work\Trino Engine"),
            Some(Path::new(
                r"\\?\C:\Users\Jane Doe\.rustup\toolchains\stable-x86_64-pc-windows-msvc",
            )),
            &env,
            false,
        );
        let find = |from: &str| prefixes.iter().find(|p| p.from == from).map(|p| p.to);
        assert_eq!(find(r"C:\Users\Jane Doe"), Some("home"));
        assert_eq!(find(r"C:\Users\Jane Doe\.cargo"), Some("cargo"));
        assert_eq!(find(r"C:\Users\Jane Doe\.rustup"), Some("rustup"));
        assert_eq!(
            find(r"C:\Users\Jane Doe\.rustup\toolchains\stable-x86_64-pc-windows-msvc"),
            Some("rustc")
        );
        assert_eq!(find(r"D:\Work\Trino Engine"), Some("trino"));
        assert_eq!(find(r"C:\Users\Jane Doe\My Projects\Space Game"), Some("."));
    }

    #[test]
    fn project_equal_to_engine_deduplicates_to_dot() {
        let env = env_of(&[("HOME", "/home/dev")]);
        let prefixes = prefixes_from(
            Path::new("/home/dev/trino"),
            Path::new("/home/dev/trino"),
            None,
            &env,
            false,
        );
        let matches: Vec<&Prefix> = prefixes
            .iter()
            .filter(|p| p.from == "/home/dev/trino")
            .collect();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].to, ".");
    }

    #[test]
    fn existing_rustflags_preserves_target_and_cfg_and_build_config_and_env() {
        let tmp = tempfile::tempdir().unwrap();
        let proj = tmp.path().join("proj");
        let cargo_home = tmp.path().join("cargo-home");
        std::fs::create_dir_all(proj.join(".cargo")).unwrap();
        std::fs::create_dir_all(&cargo_home).unwrap();
        std::fs::write(
            cargo_home.join("config.toml"),
            r#"
[build]
rustflags = ["--cfg=global_build"]
[target.wasm32-unknown-unknown]
rustflags = ["--cfg=from_cargo_home"]
"#,
        )
        .unwrap();
        std::fs::write(
            proj.join(".cargo/config.toml"),
            r#"
[target.wasm32-unknown-unknown]
rustflags = ["--cfg", "getrandom_backend=\"wasm_js\""]
[target.'cfg(target_arch = "wasm32")']
rustflags = "-C target-feature=+simd128"
[target.x86_64-unknown-linux-gnu]
rustflags = ["--cfg=linux_only"]
"#,
        )
        .unwrap();
        let ch = cargo_home.to_string_lossy().into_owned();
        let env = env_of(&[("CARGO_HOME", &ch)]);

        // wasm32 merges cargo_home + project matching cfg + project exact triple,
        // and does NOT take linux or build.rustflags.
        let wasm = existing_rustflags(&proj, "wasm32-unknown-unknown", &env);
        assert_eq!(
            wasm,
            [
                "--cfg=from_cargo_home",
                "-C",
                "target-feature=+simd128",
                "--cfg",
                "getrandom_backend=\"wasm_js\"",
            ]
        );

        // A triple with no target.<triple> falls back to build.rustflags.
        let mac = existing_rustflags(&proj, "aarch64-apple-darwin", &env);
        assert_eq!(mac, ["--cfg=global_build"]);

        // CARGO_TARGET_<TRIPLE>_RUSTFLAGS appends to target config.
        let env_target = env_of(&[
            ("CARGO_HOME", &ch),
            (
                "CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS",
                "-C opt-level=z",
            ),
        ]);
        let wasm_env = existing_rustflags(&proj, "wasm32-unknown-unknown", &env_target);
        assert!(wasm_env.contains(&"--cfg=from_cargo_home".to_string()));
        assert!(wasm_env.ends_with(&["-C".to_string(), "opt-level=z".to_string()]));

        // RUSTFLAGS env overrides config (matching Cargo).
        let env_rf = env_of(&[
            ("CARGO_HOME", &ch),
            ("RUSTFLAGS", "--cfg=from_env -D warnings"),
        ]);
        assert_eq!(
            existing_rustflags(&proj, "wasm32-unknown-unknown", &env_rf),
            ["--cfg=from_env", "-D", "warnings"]
        );

        // CARGO_ENCODED_RUSTFLAGS overrides RUSTFLAGS and preserves spaces.
        let env_enc = env_of(&[
            ("CARGO_HOME", &ch),
            ("RUSTFLAGS", "--cfg=ignored"),
            (
                "CARGO_ENCODED_RUSTFLAGS",
                "--cfg=enc\x1f-L\x1f/path with space",
            ),
        ]);
        assert_eq!(
            existing_rustflags(&proj, "wasm32-unknown-unknown", &env_enc),
            ["--cfg=enc", "-L", "/path with space"]
        );
    }

    #[test]
    fn cfg_matcher_handles_compound_expressions() {
        assert!(cfg_matches(
            r#"cfg(target_arch = "wasm32")"#,
            "wasm32-unknown-unknown"
        ));
        assert!(!cfg_matches(
            r#"cfg(target_arch = "wasm32")"#,
            "x86_64-unknown-linux-gnu"
        ));
        assert!(cfg_matches(
            r#"cfg(all(target_os = "linux", target_env = "gnu"))"#,
            "x86_64-unknown-linux-gnu"
        ));
        assert!(!cfg_matches(
            r#"cfg(all(target_os = "linux", target_env = "musl"))"#,
            "x86_64-unknown-linux-gnu"
        ));
        assert!(cfg_matches(
            r#"cfg(any(windows, target_family = "wasm"))"#,
            "wasm32-unknown-unknown"
        ));
        assert!(cfg_matches(
            r#"cfg(any(windows, target_family = "wasm"))"#,
            "x86_64-pc-windows-msvc"
        ));
        assert!(cfg_matches(r#"cfg(not(windows))"#, "aarch64-apple-darwin"));
        assert!(cfg_matches(r#"cfg(unix)"#, "aarch64-apple-darwin"));
    }
}
