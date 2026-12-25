//! Path remapping and binary-leak auditing for shipped builds (issue #283).
//!
//! `package pc` and `build web --release` (`package web`) must keep the build
//! machine's home, cargo, rustup, toolchain, engine, project and target
//! folders out of the shipped binary without losing or reordering any
//! rustflag configured by the project or the environment.
//!
//! Rather than reimplementing Cargo's config/target merging, [`apply`] lets
//! Cargo merge flags itself:
//! - When `CARGO_ENCODED_RUSTFLAGS` or `RUSTFLAGS` is set in the environment
//!   (which overrides Cargo config files), remap flags are appended via
//!   `CARGO_ENCODED_RUSTFLAGS` (`\x1f`-delimited, preserving spaces and
//!   Windows paths) and `RUSTFLAGS` is removed.
//! - Otherwise, remap flags are passed via `--config`:
//!   `target."cfg(not(any()))".rustflags=[...]` (which Cargo merges alongside
//!   every `[target.<triple>]`, `[target.'cfg(...)']`, `include`, legacy
//!   `.cargo/config` and `CARGO_TARGET_<T>_RUSTFLAGS`, in Cargo's exact order),
//!   or `build.rustflags=[...]` when only array `[build] rustflags` /
//!   `CARGO_BUILD_RUSTFLAGS` is active. When `[build] rustflags = "..."` is
//!   configured as a string (and no active `target.*` table overrides it), its
//!   whitespace-split tokens are combined with `CARGO_BUILD_RUSTFLAGS` and the
//!   remap flags via `CARGO_ENCODED_RUSTFLAGS`.
//!
//! After compilation, [`audit_binary_paths`] scans the produced executable or
//! `trino.wasm` for build-machine paths and fails with the one-line
//! `pc/src/main.rs` migration fix if any leaked (for example, an existing
//! project still calling `env!("CARGO_MANIFEST_DIR")`).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Unit separator used by Cargo's `CARGO_ENCODED_RUSTFLAGS`.
const SEP: char = '\x1f';

/// Always-true Cargo target `cfg` key that does not collide with normal
/// `[target.<triple>]` or `[target.'cfg(all())']` / `[target.'cfg(true)']`
/// string or array tables.
const REMAP_CFG_KEY: &str = "cfg(not(any()))";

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

/// How [`apply`] hands remap flags to `cargo`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RustflagsMode {
    /// Set `CARGO_ENCODED_RUSTFLAGS` and unset `RUSTFLAGS`.
    EncodedEnv(String),
    /// Append `--config <spec>` to the `cargo` command line.
    CargoConfig(String),
}

/// Apply path remapping for a packaged / release build on `triple`, keeping
/// every rustflag already in effect for `project_root`.
pub fn apply(
    cmd: &mut Command,
    project_root: &Path,
    engine_root: &Path,
    target_dir: Option<&Path>,
    triple: &str,
) -> Result<(), String> {
    let env = |k: &str| std::env::var_os(k);
    let sys = sysroot();
    let prefixes = prefixes_from(
        project_root,
        engine_root,
        target_dir,
        sys.as_deref(),
        &env,
        true,
    );
    let remap_flags: Vec<String> = prefixes.iter().map(Prefix::flag).collect();
    let mode = plan_mode(project_root, triple, &remap_flags, &env, &|| {
        rustc_cfg_facts(triple)
    })?;
    match mode {
        RustflagsMode::EncodedEnv(encoded) => {
            cmd.env("CARGO_ENCODED_RUSTFLAGS", encoded)
                .env_remove("RUSTFLAGS");
        }
        RustflagsMode::CargoConfig(spec) => {
            cmd.args(["--config", &spec]);
        }
    }
    Ok(())
}

/// Decide how to pass `remap_flags` to Cargo without losing or reordering any
/// flag configured in the environment or `.cargo/config[.toml]`.
pub(crate) fn plan_mode(
    cwd: &Path,
    triple: &str,
    remap_flags: &[String],
    env: &dyn Fn(&str) -> Option<OsString>,
    cfg_facts: &dyn Fn() -> CfgFacts,
) -> Result<RustflagsMode, String> {
    // 1. Environment `CARGO_ENCODED_RUSTFLAGS` overrides all config files.
    if let Some(encoded) = env("CARGO_ENCODED_RUSTFLAGS") {
        let s = encoded.to_string_lossy();
        let mut flags: Vec<String> = if s.is_empty() {
            Vec::new()
        } else {
            s.split(SEP).map(String::from).collect()
        };
        flags.extend(remap_flags.iter().cloned());
        return Ok(RustflagsMode::EncodedEnv(encode(&flags)));
    }
    // 2. Environment `RUSTFLAGS` overrides all config files.
    if let Some(raw) = env("RUSTFLAGS") {
        let mut flags: Vec<String> = raw
            .to_string_lossy()
            .split_whitespace()
            .map(String::from)
            .collect();
        flags.extend(remap_flags.iter().cloned());
        return Ok(RustflagsMode::EncodedEnv(encode(&flags)));
    }

    // 3. No `RUSTFLAGS` / `CARGO_ENCODED_RUSTFLAGS` in env: let Cargo merge
    //    config files itself via `--config`. Only inspect config files to see
    //    whether `[build] rustflags` is the active source (so our `--config`
    //    does not shadow it) or whether a string `[build] rustflags = "..."`
    //    must be combined via `CARGO_ENCODED_RUSTFLAGS`.
    let files = cargo_config_files(cwd, env);
    let mut build_is_string = false;
    let mut build_string_flags: Vec<String> = Vec::new();
    let mut build_array_nonempty = false;
    let mut remap_cfg_string_file: Option<PathBuf> = None;
    let mut target_entries: Vec<(String, bool)> = Vec::new(); // (spec, non_empty)

    for file in &files {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        let Ok(doc) = text.parse::<toml::Table>() else {
            continue;
        };
        if let Some(rf) = doc.get("build").and_then(|b| b.get("rustflags")) {
            match rf {
                toml::Value::String(s) => {
                    // In Cargo, a closer string `[build] rustflags` replaces
                    // any lower-precedence string value (including empty `""`).
                    build_is_string = true;
                    build_string_flags = s.split_whitespace().map(String::from).collect();
                }
                toml::Value::Array(arr) if !arr.is_empty() => {
                    build_array_nonempty = true;
                }
                _ => {}
            }
        }
        if let Some(targets) = doc.get("target").and_then(toml::Value::as_table) {
            for (spec, table) in targets {
                if let Some(rf) = table.get("rustflags") {
                    let non_empty = match rf {
                        toml::Value::String(s) => s.split_whitespace().next().is_some(),
                        toml::Value::Array(arr) => !arr.is_empty(),
                        _ => false,
                    };
                    if spec == REMAP_CFG_KEY && matches!(rf, toml::Value::String(_)) {
                        remap_cfg_string_file = Some(file.clone());
                    }
                    if non_empty {
                        target_entries.push((spec.clone(), true));
                    }
                }
            }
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
    let has_target_env =
        env(&target_env).is_some_and(|v| v.to_string_lossy().split_whitespace().next().is_some());
    let build_env_flags: Vec<String> = env("CARGO_BUILD_RUSTFLAGS")
        .map(|v| {
            v.to_string_lossy()
                .split_whitespace()
                .map(String::from)
                .collect()
        })
        .unwrap_or_default();
    let has_build_nonempty = if build_is_string {
        !build_string_flags.is_empty() || !build_env_flags.is_empty()
    } else {
        build_array_nonempty || !build_env_flags.is_empty()
    };

    // Check if any active target-specific rustflags overrides `[build] rustflags`.
    let has_active_target = if has_target_env {
        true
    } else if has_build_nonempty && !target_entries.is_empty() {
        let mut facts_cache: Option<CfgFacts> = None;
        target_entries.iter().any(|(spec, _)| {
            if spec == triple {
                return true;
            }
            if spec.starts_with("cfg(") {
                let facts = facts_cache.get_or_insert_with(cfg_facts);
                return facts.matches(spec);
            }
            false
        })
    } else {
        false
    };

    if has_build_nonempty && !has_active_target {
        if build_is_string && !build_array_nonempty {
            let mut flags = build_string_flags;
            flags.extend(build_env_flags);
            flags.extend(remap_flags.iter().cloned());
            return Ok(RustflagsMode::EncodedEnv(encode(&flags)));
        }
        return Ok(RustflagsMode::CargoConfig(format!(
            "build.rustflags={}",
            toml_array(remap_flags)
        )));
    }

    if let Some(file) = remap_cfg_string_file {
        return Err(format!(
            "{}: `[target.'{REMAP_CFG_KEY}'] rustflags` is a string, so Cargo cannot merge \
             `--remap-path-prefix` into it; write `rustflags = [...]` as an array instead",
            file.display()
        ));
    }

    Ok(RustflagsMode::CargoConfig(format!(
        "target.\"{REMAP_CFG_KEY}\".rustflags={}",
        toml_array(remap_flags)
    )))
}

fn toml_array(items: &[String]) -> String {
    let mut out = String::from("[");
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&toml::Value::String(item.clone()).to_string());
    }
    out.push(']');
    out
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

/// Collect `--remap-path-prefix` rules for home, cargo, rustup, toolchain
/// sysroot, `CARGO_TARGET_DIR` / `target_dir`, engine and project, ordered
/// shortest-first so rustc's last-match-wins rule picks the most specific
/// prefix.
pub(crate) fn prefixes_from(
    project_root: &Path,
    engine_root: &Path,
    target_dir: Option<&Path>,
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

    // 5. Target dir (`CARGO_TARGET_DIR` and the build's target_dir, for
    //    generated files under `OUT_DIR` when outside home/project).
    if let Some(td) = get("CARGO_TARGET_DIR") {
        insert(&td, "target");
    }
    if let Some(td) = target_dir {
        insert(&td.to_string_lossy(), "target");
    }

    // 6. Engine checkout (when outside the project, or overwritten by `.`
    //    below when equal).
    insert(&engine_root.to_string_lossy(), "trino");

    // 7. Project root (most specific: wins if equal to engine root).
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

/// Scan a packaged executable or release `trino.wasm` for build-machine paths
/// (home, cargo, rustup, project, engine, target dir). Fails with the list of
/// leaked paths and the one-line `pc/src/main.rs` migration fix.
pub fn audit_binary_paths(
    binary: &Path,
    project_root: &Path,
    engine_root: &Path,
    target_dir: Option<&Path>,
) -> Result<(), String> {
    let env = |k: &str| std::env::var_os(k);
    audit_binary_paths_with(binary, project_root, engine_root, target_dir, &env)
}

pub(crate) fn audit_binary_paths_with(
    binary: &Path,
    project_root: &Path,
    engine_root: &Path,
    target_dir: Option<&Path>,
    env: &dyn Fn(&str) -> Option<OsString>,
) -> Result<(), String> {
    audit_binary_paths_impl(binary, project_root, engine_root, target_dir, env, &|p| {
        p.exists()
    })
}

fn audit_binary_paths_impl(
    binary: &Path,
    project_root: &Path,
    engine_root: &Path,
    target_dir: Option<&Path>,
    env: &dyn Fn(&str) -> Option<OsString>,
    path_exists: &dyn Fn(&Path) -> bool,
) -> Result<(), String> {
    let bytes = std::fs::read(binary).map_err(|e| format!("{}: {e}", binary.display()))?;
    let mut needles: BTreeMap<String, &'static str> = BTreeMap::new();
    let mut add = |raw: &str, label: &'static str| {
        let Some(norm) = normalize_prefix(raw) else {
            return;
        };
        if norm.len() >= 2 {
            needles.entry(norm.clone()).or_insert(label);
            if norm.contains('\\') {
                let fwd = norm.replace('\\', "/");
                needles.entry(fwd).or_insert(label);
            }
        }
        if let Ok(canon) = std::fs::canonicalize(&norm)
            && let Some(canon) = normalize_prefix(&canon.to_string_lossy())
            && canon.len() >= 2
        {
            needles.entry(canon.clone()).or_insert(label);
            if canon.contains('\\') {
                needles.entry(canon.replace('\\', "/")).or_insert(label);
            }
        }
    };

    let get = |k: &str| {
        env(k)
            .map(|v| v.to_string_lossy().into_owned())
            .filter(|v| !v.is_empty())
    };
    if let Some(h) = get("HOME") {
        add(&h, "home");
    }
    if let Some(u) = get("USERPROFILE") {
        add(&u, "home");
    }
    if let Some(c) = get("CARGO_HOME") {
        add(&c, "cargo");
    }
    if let Some(r) = get("RUSTUP_HOME") {
        add(&r, "rustup");
    }
    add(&project_root.to_string_lossy(), "project");
    add(&engine_root.to_string_lossy(), "engine");
    if let Some(td) = get("CARGO_TARGET_DIR") {
        add(&td, "target_dir");
    }
    if let Some(td) = target_dir {
        add(&td.to_string_lossy(), "target_dir");
    }

    let mut leaked = Vec::new();
    for (needle, label) in &needles {
        if binary_leaks_path(&bytes, needle, path_exists) {
            leaked.push(format!("  - {label}: `{needle}`"));
        }
    }
    if leaked.is_empty() {
        return Ok(());
    }
    Err(format!(
        "packaged binary `{}` still contains build-machine path(s):\n{}\n\
         In an existing PC host (`pc/src/main.rs`), replace:\n  \
           let root = std::path::Path::new(env!(\"CARGO_MANIFEST_DIR\")).join(\"..\");\n\
         with:\n  \
           let root = trino_runner_pc::project_root!();\n\
         Also check any crate embedding `env!(\"CARGO_MANIFEST_DIR\")` or `env!(\"OUT_DIR\")` at runtime.",
        binary.display(),
        leaked.join("\n")
    ))
}

/// Characters that continue a path before a single-component root.
fn is_path_prefix_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'/' | b'\\' | b'.' | b'-' | b'_')
}

/// Characters that continue a single path component after a prefix.
fn is_path_component_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')
}

/// Whether `bytes[..pos]` ends in a path-char run that already contains a
/// separator (e.g. `/rustc/.../src/...` or `crates/core/src/...`). Glued
/// non-path text without a separator (e.g. `ver TMDL/src/...`, `CARGO/src/...`,
/// `value/src/...`) returns `false` so leaks glued in `.rodata` are still caught.
fn preceded_by_parent_path(bytes: &[u8], pos: usize) -> bool {
    let mut i = pos;
    while i > 0 && is_path_prefix_char(bytes[i - 1]) {
        i -= 1;
        if matches!(bytes[i], b'/' | b'\\') {
            return true;
        }
    }
    false
}

/// Whether the component continuation at `end` names a distinct existing
/// sibling directory on disk (e.g. `HOME=/home/a` seeing `/home/alice` when
/// `/home/alice` actually exists). When in doubt, returns `false` so leaks
/// glued to following text (`.../proj..called`, `.../projcalled`) are flagged.
fn sibling_dir_exists(
    bytes: &[u8],
    pos: usize,
    end: usize,
    path_exists: &dyn Fn(&Path) -> bool,
) -> bool {
    let mut stop = end;
    while stop < bytes.len() && is_path_component_cont(bytes[stop]) {
        stop += 1;
    }
    if stop == end {
        return false;
    }
    let Ok(cand) = std::str::from_utf8(&bytes[pos..stop]) else {
        return false;
    };
    path_exists(Path::new(cand))
}

/// Whether `norm` is a single-component root such as `/src`, `/game`,
/// `/trino`, `/root`, or `C:\src`.
fn is_single_component_root(norm: &str) -> bool {
    let rest = if let Some(r) = norm.strip_prefix('/') {
        r
    } else {
        let bytes = norm.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\')
        {
            &norm[3..]
        } else {
            return false;
        }
    };
    !rest.is_empty() && !rest.contains(['/', '\\'])
}

/// Check whether `bytes` leaks `needle`:
/// - Multi-component prefixes (`/home/user/proj`, `/home/a`, `C:\Users\x\proj`):
///   any substring occurrence counts, even when `.rodata` packs `&str`
///   literals with no separator (`ver TMDL/home/.../xtask..called`); only
///   ignored if the continuation proves a distinct existing sibling folder.
/// - Single-component roots (`/src`, `/work`, `/game`, `/trino`, ...): ignore
///   nested paths (`preceded_by_parent_path`), require a following separator,
///   and require some ancestor of the cited path below the root to exist on
///   disk (handling glued tails like `.../xtask..called` or `.../main.rscalled`).
fn binary_leaks_path(bytes: &[u8], needle: &str, path_exists: &dyn Fn(&Path) -> bool) -> bool {
    let b = needle.as_bytes();
    if b.is_empty() || bytes.len() < b.len() {
        return false;
    }
    let single = is_single_component_root(needle);
    let mut start = 0;
    while start + b.len() <= bytes.len() {
        let Some(rel) = bytes[start..].windows(b.len()).position(|w| w == b) else {
            break;
        };
        let pos = start + rel;
        let end = pos + b.len();
        start = pos + 1;

        if !single {
            if end < bytes.len()
                && is_path_component_cont(bytes[end])
                && sibling_dir_exists(bytes, pos, end, path_exists)
            {
                continue;
            }
            return true;
        }

        if preceded_by_parent_path(bytes, pos) {
            continue;
        }
        // Single-component root: must be followed by a separator (so
        // `/gamepad.rs` is not `/game`) and a cited subpath/ancestor on disk.
        if end >= bytes.len() || !matches!(bytes[end], b'/' | b'\\') {
            continue;
        }
        if cited_subpath_exists(bytes, pos, needle.len(), path_exists) {
            return true;
        }
    }
    false
}

/// Whether `s` or any of its path ancestors strictly below `root_len` exists.
fn any_ancestor_exists(mut s: &str, root_len: usize, path_exists: &dyn Fn(&Path) -> bool) -> bool {
    loop {
        let trimmed = s.trim_end_matches(['/', '\\']);
        if trimmed.len() <= root_len {
            return false;
        }
        if path_exists(Path::new(trimmed)) {
            return true;
        }
        if let Some(no_dot) = trimmed.strip_suffix('.')
            && no_dot.trim_end_matches(['/', '\\']).len() > root_len
            && path_exists(Path::new(no_dot))
        {
            return true;
        }
        let Some(sep) = trimmed.rfind(['/', '\\']) else {
            return false;
        };
        if sep <= root_len {
            return false;
        }
        s = &trimmed[..sep];
    }
}

/// Extract the candidate path starting at `pos` (known to start with a
/// `root_len`-byte single-component root + separator) and check whether the
/// cited file/directory or any ancestor below the root exists on disk.
fn cited_subpath_exists(
    bytes: &[u8],
    pos: usize,
    root_len: usize,
    path_exists: &dyn Fn(&Path) -> bool,
) -> bool {
    let mut stop = pos + root_len + 1;
    while stop < bytes.len() {
        let ch = bytes[stop];
        if !(0x20..0x7f).contains(&ch)
            || matches!(
                ch,
                b'"' | b'\''
                    | b'<'
                    | b'>'
                    | b'|'
                    | b'*'
                    | b'?'
                    | b','
                    | b';'
                    | b'('
                    | b')'
                    | b'['
                    | b']'
                    | b'{'
                    | b'}'
            )
            || (ch == b':' && stop > pos + 2)
        {
            break;
        }
        stop += 1;
    }
    let Ok(span) = std::str::from_utf8(&bytes[pos..stop]) else {
        return false;
    };
    let mut cand = span.trim_end_matches([' ', '\t']);
    loop {
        if cand.trim_end_matches(['/', '\\']).len() <= root_len {
            return false;
        }
        if any_ancestor_exists(cand, root_len, path_exists) {
            return true;
        }
        // `.rodata` frequently glues `env!("CARGO_MANIFEST_DIR")` directly to
        // `.join("..")` (`.../xtask..called` or `.../xtask../scenes/...`).
        if let Some(dotdot) = cand.find("..")
            && dotdot > root_len
            && any_ancestor_exists(&cand[..dotdot], root_len, path_exists)
        {
            return true;
        }
        // Also try progressively shorter prefixes before whitespace, so
        // `prefix /src/my game/main.rs suffix` still matches `/src/my game/main.rs`.
        let Some(ws) = cand.rfind([' ', '\t']) else {
            return false;
        };
        cand = cand[..ws].trim_end_matches([' ', '\t']);
    }
}

/// Config files Cargo reads for `cwd` (following `include = [...]` and
/// preferring legacy `.cargo/config` over `.cargo/config.toml` in the same
/// folder, matching Cargo's exact order), lowest-precedence first.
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

    let mut seen_dirs: BTreeSet<PathBuf> = BTreeSet::new();
    let mut seen_files: BTreeSet<PathBuf> = BTreeSet::new();
    let mut out = Vec::new();
    for dir in dirs {
        let key = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !seen_dirs.insert(key) {
            continue;
        }
        // Cargo prefers legacy `config` over `config.toml` when both exist.
        let legacy = dir.join("config");
        let modern = dir.join("config.toml");
        let chosen = if legacy.is_file() {
            Some(legacy)
        } else if modern.is_file() {
            Some(modern)
        } else {
            None
        };
        if let Some(file) = chosen {
            collect_with_includes(&file, &mut seen_files, &mut out);
        }
    }
    out
}

/// Recursively load `include`d config files before `file` (Cargo evaluates
/// included files at lower precedence than the including file).
fn collect_with_includes(file: &Path, seen: &mut BTreeSet<PathBuf>, out: &mut Vec<PathBuf>) {
    let key = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    if !seen.insert(key) {
        return;
    }
    if let Ok(text) = std::fs::read_to_string(file)
        && let Ok(doc) = text.parse::<toml::Table>()
        && let Some(inc) = doc.get("include").and_then(toml::Value::as_array)
        && let Some(parent) = file.parent()
    {
        for item in inc {
            let rel = match item {
                toml::Value::String(s) => Some(s.as_str()),
                toml::Value::Table(t) => t.get("path").and_then(toml::Value::as_str),
                _ => None,
            };
            if let Some(rel) = rel {
                let target = parent.join(rel);
                if target.is_file() {
                    collect_with_includes(&target, seen, out);
                }
            }
        }
    }
    out.push(file.to_path_buf());
}

/// Exact `cfg` predicates reported by `rustc --print cfg --target <triple>`.
#[derive(Clone, Debug, Default)]
pub(crate) struct CfgFacts {
    flags: BTreeSet<String>,
    kvs: BTreeSet<(String, String)>,
}

impl CfgFacts {
    pub(crate) fn parse(stdout: &str) -> CfgFacts {
        let mut facts = CfgFacts::default();
        for line in stdout.lines() {
            let line = line.trim();
            if line.is_empty() {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                facts
                    .kvs
                    .insert((k.trim().to_string(), v.trim().trim_matches('"').to_string()));
            } else {
                facts.flags.insert(line.to_string());
            }
        }
        facts
    }

    pub(crate) fn matches(&self, spec: &str) -> bool {
        let Some(inner) = spec
            .trim()
            .strip_prefix("cfg(")
            .and_then(|s| s.strip_suffix(')'))
        else {
            return false;
        };
        self.eval(inner.trim())
    }

    fn eval(&self, expr: &str) -> bool {
        let e = expr.trim();
        if e == "true" {
            return true;
        }
        if e == "false" {
            return false;
        }
        if let Some(rest) = e.strip_prefix("all(").and_then(|s| s.strip_suffix(')')) {
            return split_cfg_args(rest).into_iter().all(|a| self.eval(a));
        }
        if let Some(rest) = e.strip_prefix("any(").and_then(|s| s.strip_suffix(')')) {
            return split_cfg_args(rest).into_iter().any(|a| self.eval(a));
        }
        if let Some(rest) = e.strip_prefix("not(").and_then(|s| s.strip_suffix(')')) {
            return !self.eval(rest);
        }
        if let Some((k, v)) = e.split_once('=') {
            return self
                .kvs
                .contains(&(k.trim().to_string(), v.trim().trim_matches('"').to_string()));
        }
        self.flags.contains(e)
    }
}

/// Query `rustc --print cfg --target <triple>`.
fn rustc_cfg_facts(triple: &str) -> CfgFacts {
    let rustc = std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into());
    let out = Command::new(rustc)
        .args(["--print", "cfg", "--target", triple])
        .output();
    match out {
        Ok(o) if o.status.success() => CfgFacts::parse(&String::from_utf8_lossy(&o.stdout)),
        _ => CfgFacts::default(),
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
    fn prefixes_cover_home_cargo_rustup_sysroot_target_engine_and_project_ordered_shortest_first() {
        let env = env_of(&[
            ("HOME", "/home/alice"),
            ("CARGO_HOME", "/home/alice/.cargo"),
            ("RUSTUP_HOME", "/home/alice/.rustup"),
            ("CARGO_TARGET_DIR", "/var/tmp/trino-out"),
        ]);
        let prefixes = prefixes_from(
            Path::new("/home/alice/my games/cool game"),
            Path::new("/home/alice/trino"),
            Some(Path::new("/var/tmp/trino-out")),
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
        assert_eq!(find("/var/tmp/trino-out"), Some("target"));
        assert_eq!(
            find("/home/alice/.rustup/toolchains/stable-x86_64-unknown-linux-gnu"),
            Some("rustc")
        );
        assert_eq!(find("/home/alice/trino"), Some("trino"));
        assert_eq!(find("/home/alice/my games/cool game"), Some("."));
        // Spaces survive intact in both TOML array and CARGO_ENCODED_RUSTFLAGS.
        let flags: Vec<String> = prefixes.iter().map(Prefix::flag).collect();
        let arr = toml_array(&flags);
        assert!(
            arr.contains("\"--remap-path-prefix=/home/alice/my games/cool game=.\""),
            "{arr}"
        );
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
            Some(Path::new(r"E:\Build Cache\target")),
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
        assert_eq!(find(r"E:\Build Cache\target"), Some("target"));
        assert_eq!(
            find(r"C:\Users\Jane Doe\.rustup\toolchains\stable-x86_64-pc-windows-msvc"),
            Some("rustc")
        );
        assert_eq!(find(r"D:\Work\Trino Engine"), Some("trino"));
        assert_eq!(find(r"C:\Users\Jane Doe\My Projects\Space Game"), Some("."));
        // TOML array escapes Windows backslashes cleanly.
        let flags: Vec<String> = prefixes.iter().map(Prefix::flag).collect();
        let parsed: toml::Table = format!("rf = {}", toml_array(&flags)).parse().unwrap();
        let list: Vec<&str> = parsed["rf"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(list.contains(&r"--remap-path-prefix=C:\Users\Jane Doe\My Projects\Space Game=."));
    }

    #[test]
    fn project_equal_to_engine_deduplicates_to_dot() {
        let env = env_of(&[("HOME", "/home/dev")]);
        let prefixes = prefixes_from(
            Path::new("/home/dev/trino"),
            Path::new("/home/dev/trino"),
            None,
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

    #[cfg(unix)]
    #[test]
    fn canonicalize_remaps_both_symlink_and_real_target_paths() {
        use std::os::unix::fs::symlink;
        let tmp = tempfile::tempdir().unwrap();
        let real = tmp.path().join("real-project");
        let link = tmp.path().join("link-project");
        std::fs::create_dir_all(&real).unwrap();
        symlink(&real, &link).unwrap();
        let env = env_of(&[]);
        let prefixes = prefixes_from(&link, &real, None, None, &env, true);
        let link_str = link.to_string_lossy().into_owned();
        let real_canon = real.canonicalize().unwrap().to_string_lossy().into_owned();
        assert!(
            prefixes.iter().any(|p| p.from == link_str && p.to == "."),
            "symlink path missing: {prefixes:?}"
        );
        assert!(
            prefixes.iter().any(|p| p.from == real_canon && p.to == "."),
            "canonical path missing: {prefixes:?}"
        );
    }

    #[test]
    fn audit_binary_paths_detects_leaks_and_prints_migration_fix() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("game");
        let env = env_of(&[
            ("HOME", "/home/builder"),
            ("CARGO_TARGET_DIR", "/var/tmp/custom-target"),
        ]);
        std::fs::write(&bin, b"clean binary payload").unwrap();
        audit_binary_paths_with(
            &bin,
            Path::new("/home/builder/my-game"),
            Path::new("/home/builder/trino"),
            Some(Path::new("/var/tmp/custom-target")),
            &env,
        )
        .unwrap();

        // Leaking an existing project's CARGO_MANIFEST_DIR fails with the exact fix.
        std::fs::write(&bin, b"prefix /home/builder/my-game/pc suffix").unwrap();
        let err = audit_binary_paths_with(
            &bin,
            Path::new("/home/builder/my-game"),
            Path::new("/home/builder/trino"),
            Some(Path::new("/var/tmp/custom-target")),
            &env,
        )
        .unwrap_err();
        assert!(err.contains("/home/builder/my-game"), "{err}");
        assert!(err.contains("trino_runner_pc::project_root!()"), "{err}");

        // Leaking an external CARGO_TARGET_DIR is also caught.
        std::fs::write(&bin, b"gen /var/tmp/custom-target/out/gen.rs").unwrap();
        let err = audit_binary_paths_with(
            &bin,
            Path::new("/home/builder/my-game"),
            Path::new("/home/builder/trino"),
            Some(Path::new("/var/tmp/custom-target")),
            &env,
        )
        .unwrap_err();
        assert!(err.contains("/var/tmp/custom-target"), "{err}");
    }

    #[test]
    fn audit_binary_paths_handles_short_single_component_roots_without_false_positives() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("game");
        let env = env_of(&[("HOME", "/home/a")]);

        // Clean binary containing every common container-root false positive
        // (nested `/src`, `/gamepad.rs`, `/home/alice`, bare roots, and
        // non-existent virtual paths under single-component roots).
        let clean_payload = b"\0/rustc/deadbeef/library/core/src/panicking.rs\0\
            wgpu-29.0.4/src/lib.rs\0\
            crates/platform-pc/src/gamepad.rs\0\
            /gamepad.rs\0\
            /home/alice/saves/slot1\0\
            foo/work/bar\0foo/build/bar\0foo/code/bar\0foo/data/bar\0\
            crates/trino/src/lib.rs\0\
            \"/src\" \"/work\" \"/build\" \"/game\" \"/code\" \"/data\" \"/trino\"\0\
            \"/src/virtual\" \"/work/virtual\" \"/build/virtual\" \"/game/hud\" \
            \"/code/virtual\" \"/data/ui/title.png\" \"/trino/virtual\"\0";
        std::fs::write(&bin, clean_payload).unwrap();

        let seven: [(&str, bool, &str); 7] = [
            ("/src", false, "/src/pc/src/main.rs"),
            ("/work", false, "/work/my game/main.rs"),
            ("/build", false, "/build/Cargo.toml"),
            ("/game", false, "/game/pc"),
            ("/code", false, "/code/src/lib.rs"),
            ("/data", false, "/data/assets/hero.png"),
            ("/trino", true, "/trino/crates/core/src/lib.rs"),
        ];

        for &(root, is_engine, real_file) in &seven {
            let (proj, eng) = if is_engine {
                (Path::new("/opt/my-project"), Path::new(root))
            } else {
                (Path::new(root), Path::new("/opt/trino-engine"))
            };
            let exists = |p: &Path| p == Path::new(real_file) || p == Path::new("/home/alice");

            // 1. Clean binary (with all false positives + nonexistent subpaths) passes.
            std::fs::write(&bin, clean_payload).unwrap();
            audit_binary_paths_impl(&bin, proj, eng, None, &env, &exists)
                .unwrap_or_else(|e| panic!("false positive for root `{root}`:\n{e}"));

            // 2. Real leaked file under that root (in a panic string or embedded literal)
            //    is caught when the cited file exists on disk.
            let leaked_payload = format!("panicked at {real_file}:42:5 trailing text");
            std::fs::write(&bin, leaked_payload.as_bytes()).unwrap();
            let err = audit_binary_paths_impl(&bin, proj, eng, None, &env, &exists)
                .expect_err(&format!("missed true leak `{real_file}` for root `{root}`"));
            assert!(
                err.contains(root) && err.contains("trino_runner_pc::project_root!()"),
                "root `{root}` error:\n{err}"
            );
        }

        // Multi-component home `/home/a` ignores `/home/alice/saves` only when
        // `/home/alice` is proven to exist on disk; when in doubt, flags it.
        std::fs::write(&bin, b"prefix /home/alice/saves suffix").unwrap();
        audit_binary_paths_impl(
            &bin,
            Path::new("/opt/my-project"),
            Path::new("/opt/trino-engine"),
            None,
            &env,
            &|p| p == Path::new("/home/alice"),
        )
        .unwrap();
        let err = audit_binary_paths_impl(
            &bin,
            Path::new("/opt/my-project"),
            Path::new("/opt/trino-engine"),
            None,
            &env,
            &|_| false,
        )
        .unwrap_err();
        assert!(err.contains("/home/a"), "{err}");

        std::fs::write(&bin, b"prefix /home/a/my-game/pc suffix").unwrap();
        let err = audit_binary_paths_impl(
            &bin,
            Path::new("/opt/my-project"),
            Path::new("/opt/trino-engine"),
            None,
            &env,
            &|_| false,
        )
        .unwrap_err();
        assert!(err.contains("/home/a"), "{err}");
    }

    #[test]
    fn audit_binary_paths_catches_glued_rodata_strings_for_long_and_short_roots() {
        let tmp = tempfile::tempdir().unwrap();
        let bin = tmp.path().join("game");
        let env = env_of(&[("HOME", "/home/builder")]);

        // Real LLVM `.rodata` packs `&str` literals with no separator: a letter
        // immediately before the path and `..` or a letter immediately after.
        let long_proj = "/home/builder/my-project";
        let long_cases = [
            format!("...ver TMDL{long_proj}/xtask../scenes/showc..."),
            format!("...and save again)\nCARGO{long_proj}/xtask..called `Result::unwrap()`"),
            format!("...and save again)\nCARGO{long_proj}..called `Result::unwrap()`"),
            format!("...ver TMDL{long_proj}called"),
        ];
        for payload in &long_cases {
            std::fs::write(&bin, payload.as_bytes()).unwrap();
            let err = audit_binary_paths_impl(
                &bin,
                Path::new(long_proj),
                Path::new("/opt/trino-engine"),
                None,
                &env,
                &|_| false,
            )
            .expect_err(&format!("missed glued long-prefix leak:\n{payload}"));
            assert!(
                err.contains(long_proj) && err.contains("trino_runner_pc::project_root!()"),
                "{err}"
            );
        }

        // All seven single-component roots with both glued patterns + glued
        // filename tail (`value/<root>/pc/src/main.rscalled` -> `<root>/pc/src` exists).
        let seven: [(&str, bool); 7] = [
            ("/src", false),
            ("/work", false),
            ("/build", false),
            ("/game", false),
            ("/code", false),
            ("/data", false),
            ("/trino", true),
        ];
        for &(root, is_engine) in &seven {
            let (proj, eng) = if is_engine {
                (Path::new("/opt/my-project"), Path::new(root))
            } else {
                (Path::new(root), Path::new("/opt/trino-engine"))
            };
            let existing_xtask = format!("{root}/xtask");
            let existing_pc_src = format!("{root}/pc/src");
            let exists =
                |p: &Path| p == Path::new(&existing_xtask) || p == Path::new(&existing_pc_src);

            let glued_cases = [
                format!("...ver TMDL{root}/xtask../scenes/showc..."),
                format!("...and save again)\nCARGO{root}/xtask..called `Result::unwrap()`"),
                format!("value{root}/pc/src/main.rscalled"),
            ];
            for payload in &glued_cases {
                std::fs::write(&bin, payload.as_bytes()).unwrap();
                let err = audit_binary_paths_impl(&bin, proj, eng, None, &env, &exists)
                    .expect_err(&format!("missed glued leak for `{root}`:\n{payload}"));
                assert!(
                    err.contains(root) && err.contains("trino_runner_pc::project_root!()"),
                    "root `{root}`:\n{err}"
                );
            }
        }
    }

    #[test]
    fn plan_mode_accepts_string_build_rustflags_via_encoded_env() {
        let tmp = tempfile::tempdir().unwrap();
        let ch = tmp.path().join("cargo-home");
        std::fs::create_dir_all(&ch).unwrap();
        std::fs::write(
            ch.join("config.toml"),
            "[build]\nrustflags = \"--cfg=from_home\"\n",
        )
        .unwrap();
        let proj = tmp.path().join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        let ch_str = ch.to_string_lossy().into_owned();
        let env = env_of(&[("CARGO_HOME", &ch_str)]);

        // String `[build] rustflags` in `~/.cargo/config.toml` is accepted via CARGO_ENCODED_RUSTFLAGS.
        let mode = plan_mode(
            &proj,
            &host_triple(),
            &["--remap-path-prefix=/a=/b".into()],
            &env,
            &CfgFacts::default,
        )
        .unwrap();
        assert_eq!(
            mode,
            RustflagsMode::EncodedEnv("--cfg=from_home\x1f--remap-path-prefix=/a=/b".into())
        );

        // Project string `[build] rustflags` overrides home string, and CARGO_BUILD_RUSTFLAGS appends.
        std::fs::create_dir_all(proj.join(".cargo")).unwrap();
        std::fs::write(
            proj.join(".cargo/config.toml"),
            "[build]\nrustflags = \"--cfg=from_proj --cfg=second\"\n",
        )
        .unwrap();
        let env2 = env_of(&[
            ("CARGO_HOME", &ch_str),
            ("CARGO_BUILD_RUSTFLAGS", "--cfg=from_env"),
        ]);
        let mode2 = plan_mode(
            &proj,
            &host_triple(),
            &["--remap-path-prefix=/a=/b".into()],
            &env2,
            &CfgFacts::default,
        )
        .unwrap();
        assert_eq!(
            mode2,
            RustflagsMode::EncodedEnv(
                "--cfg=from_proj\x1f--cfg=second\x1f--cfg=from_env\x1f--remap-path-prefix=/a=/b"
                    .into()
            )
        );
    }

    #[test]
    fn cfg_facts_matches_rustc_output_including_true_not_vendor_and_debug_assertions() {
        let host = host_triple();
        let facts = rustc_cfg_facts(&host);
        assert!(facts.matches("cfg(true)"));
        assert!(!facts.matches("cfg(false)"));
        assert!(facts.matches("cfg(all())"));
        assert!(facts.matches("cfg(not(any()))"));
        assert!(!facts.matches("cfg(not(debug_assertions))"));
        if cfg!(unix) {
            assert!(facts.matches("cfg(unix)"));
            assert!(!facts.matches("cfg(windows)"));
        }
        if cfg!(target_pointer_width = "64") {
            assert!(facts.matches("cfg(target_pointer_width = \"64\")"));
        }
    }

    /// Parse the user-supplied rustflags out of `cargo rustc -v` stderr.
    fn rustc_user_flags(stderr: &str) -> Vec<String> {
        let line = stderr
            .lines()
            .find(|l| l.contains("Running `") && l.contains("--crate-name probe "))
            .unwrap_or_else(|| panic!("no `Running` rustc line in:\n{stderr}"));
        let start = line.find("Running `").unwrap() + "Running `".len();
        let inner = line[start..].trim_end_matches('`');
        let tokens = shell_split(inner);
        // Keep only the test-injected flags (`--cfg=...`, `-C`, `target-cpu=...`,
        // `--remap-path-prefix=...`) in the exact order rustc received them.
        let mut out = Vec::new();
        let mut i = 0;
        while i < tokens.len() {
            let t = &tokens[i];
            if t.starts_with("--cfg=p_") || t.starts_with("--remap-path-prefix=") {
                out.push(t.clone());
            } else if t == "-C"
                && let Some(next) = tokens.get(i + 1)
                && next.starts_with("target-cpu=")
            {
                out.push(format!("-C {next}"));
                i += 1;
            } else if t.starts_with("-Ctarget-cpu=") {
                out.push(format!("-C {}", &t[2..]));
            }
            i += 1;
        }
        out
    }

    /// Split a Cargo verbose `Running` command respecting single/double quotes.
    fn shell_split(s: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut cur = String::new();
        let mut quote: Option<char> = None;
        for ch in s.chars() {
            match (quote, ch) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), c) => cur.push(c),
                (None, '\'' | '"') => quote = Some(ch),
                (None, c) if c.is_ascii_whitespace() => {
                    if !cur.is_empty() {
                        out.push(std::mem::take(&mut cur));
                    }
                }
                (None, c) => cur.push(c),
            }
        }
        if !cur.is_empty() {
            out.push(cur);
        }
        out
    }

    /// Compare real Cargo configuration & environment cases (34+ cases)
    /// against `cargo rustc -v`: every user flag must survive in the exact
    /// same relative order as plain Cargo, with `--remap-path-prefix` present
    /// (including string `[build] rustflags = "..."` in project or `$CARGO_HOME`).
    #[test]
    fn cargo_config_parity_34_cases_match_cargo_rustc_verbose() {
        let host = host_triple();
        let host_env_key = format!(
            "CARGO_TARGET_{}_RUSTFLAGS",
            host.chars()
                .map(|c| match c {
                    '-' | '.' => '_',
                    c => c.to_ascii_uppercase(),
                })
                .collect::<String>()
        );
        let facts = rustc_cfg_facts(&host);
        let os_cfg = if cfg!(windows) { "windows" } else { "unix" };
        let vendor = facts
            .kvs
            .iter()
            .find(|(k, _)| k == "target_vendor")
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| "unknown".into());
        let ptr_width = facts
            .kvs
            .iter()
            .find(|(k, _)| k == "target_pointer_width")
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| "64".into());

        struct Case {
            name: &'static str,
            files: Vec<(&'static str, String)>,
            cargo_home_config: Option<String>,
            env: Vec<(String, String)>,
        }
        let c = |name: &'static str,
                 files: Vec<(&'static str, String)>,
                 env: Vec<(String, String)>| Case {
            name,
            files,
            cargo_home_config: None,
            env,
        };

        let cases: Vec<Case> = vec![
            // 1. Plain project.
            c("01 plain", vec![], vec![]),
            // 2. [target.<host>] array.
            c(
                "02 target array",
                vec![(".cargo/config.toml", format!("[target.{host}]\nrustflags = [\"--cfg=p_t\"]\n"))],
                vec![],
            ),
            // 3. [target.<host>] string.
            c(
                "03 target string",
                vec![(".cargo/config.toml", format!("[target.{host}]\nrustflags = \"--cfg=p_ts\"\n"))],
                vec![],
            ),
            // 4. [target.'cfg(unix|windows)'] array.
            c(
                "04 cfg os array",
                vec![(".cargo/config.toml", format!("[target.'cfg({os_cfg})']\nrustflags = [\"--cfg=p_os\"]\n"))],
                vec![],
            ),
            // 5. [target.'cfg(unix|windows)'] string.
            c(
                "05 cfg os string",
                vec![(".cargo/config.toml", format!("[target.'cfg({os_cfg})']\nrustflags = \"--cfg=p_oss\"\n"))],
                vec![],
            ),
            // 6. [target.<host>] + [target.'cfg(unix|windows)'] arrays (triple before cfg!).
            c(
                "06 triple + cfg arrays order",
                vec![(
                    ".cargo/config.toml",
                    format!(
                        "[target.{host}]\nrustflags = [\"--cfg=p_first\", \"-C\", \"target-cpu=generic\"]\n\
                         [target.'cfg({os_cfg})']\nrustflags = [\"--cfg=p_second\", \"-C\", \"target-cpu=native\"]\n"
                    ),
                )],
                vec![],
            ),
            // 7. [target.<host>] + [target.'cfg(unix|windows)'] strings (triple before cfg!).
            c(
                "07 triple + cfg strings order",
                vec![(
                    ".cargo/config.toml",
                    format!(
                        "[target.{host}]\nrustflags = \"--cfg=p_s1\"\n\
                         [target.'cfg({os_cfg})']\nrustflags = \"--cfg=p_s2\"\n"
                    ),
                )],
                vec![],
            ),
            // 8. [target.<host>] array in parent + child (concatenated).
            c(
                "08 target array in parent + child",
                vec![
                    ("../.cargo/config.toml", format!("[target.{host}]\nrustflags = [\"--cfg=p_parent\"]\n")),
                    (".cargo/config.toml", format!("[target.{host}]\nrustflags = [\"--cfg=p_child\"]\n")),
                ],
                vec![],
            ),
            // 9. [target.<host>] string in parent + child (only closest wins).
            c(
                "09 target string in parent + child",
                vec![
                    ("../.cargo/config.toml", format!("[target.{host}]\nrustflags = \"--cfg=p_parent\"\n")),
                    (".cargo/config.toml", format!("[target.{host}]\nrustflags = \"--cfg=p_child\"\n")),
                ],
                vec![],
            ),
            // 10. include = ["extra.toml"] with target array.
            c(
                "10 include target array",
                vec![
                    (".cargo/config.toml", "include = [\"extra.toml\"]\n".into()),
                    (".cargo/extra.toml", format!("[target.{host}]\nrustflags = [\"--cfg=p_inc\"]\n")),
                ],
                vec![],
            ),
            // 11. include = ["extra.toml"] with target string.
            c(
                "11 include target string",
                vec![
                    (".cargo/config.toml", "include = [\"extra.toml\"]\n".into()),
                    (".cargo/extra.toml", format!("[target.{host}]\nrustflags = \"--cfg=p_incs\"\n")),
                ],
                vec![],
            ),
            // 12. include table with optional = true (present).
            c(
                "12 include optional table present",
                vec![
                    (".cargo/config.toml", "include = [{ path = \"opt.toml\", optional = true }]\n".into()),
                    (".cargo/opt.toml", format!("[target.{host}]\nrustflags = [\"--cfg=p_opt\"]\n")),
                ],
                vec![],
            ),
            // 13. include table with optional = true (missing).
            c(
                "13 include optional table missing",
                vec![(".cargo/config.toml", "include = [{ path = \"missing.toml\", optional = true }]\n".into())],
                vec![],
            ),
            // 14. Both .cargo/config and .cargo/config.toml in same folder (config wins).
            c(
                "14 legacy config over config.toml",
                vec![
                    (".cargo/config", format!("[target.{host}]\nrustflags = [\"--cfg=p_legacy\"]\n")),
                    (".cargo/config.toml", format!("[target.{host}]\nrustflags = [\"--cfg=p_modern\"]\n")),
                ],
                vec![],
            ),
            // 15. cfg(true).
            c(
                "15 cfg(true)",
                vec![(".cargo/config.toml", "[target.'cfg(true)']\nrustflags = [\"--cfg=p_true\"]\n".into())],
                vec![],
            ),
            // 16. cfg(false).
            c(
                "16 cfg(false)",
                vec![(".cargo/config.toml", "[target.'cfg(false)']\nrustflags = [\"--cfg=p_false\"]\n".into())],
                vec![],
            ),
            // 17. cfg(all()).
            c(
                "17 cfg(all())",
                vec![(".cargo/config.toml", "[target.'cfg(all())']\nrustflags = [\"--cfg=p_all\"]\n".into())],
                vec![],
            ),
            // 18. cfg(target_vendor = "<host vendor>").
            c(
                "18 cfg(target_vendor)",
                vec![(".cargo/config.toml", format!("[target.'cfg(target_vendor = \"{vendor}\")']\nrustflags = [\"--cfg=p_vend\"]\n"))],
                vec![],
            ),
            // 19. cfg(not(target_vendor = "<host vendor>")).
            c(
                "19 cfg(not(target_vendor))",
                vec![(".cargo/config.toml", format!("[target.'cfg(not(target_vendor = \"{vendor}\"))']\nrustflags = [\"--cfg=p_nvend\"]\n"))],
                vec![],
            ),
            // 20. cfg(target_pointer_width).
            c(
                "20 cfg(target_pointer_width)",
                vec![(".cargo/config.toml", format!("[target.'cfg(target_pointer_width = \"{ptr_width}\")']\nrustflags = [\"--cfg=p_pw\"]\n"))],
                vec![],
            ),
            // 21. cfg(target_has_atomic = "64").
            c(
                "21 cfg(target_has_atomic)",
                vec![(".cargo/config.toml", "[target.'cfg(target_has_atomic = \"64\")']\nrustflags = [\"--cfg=p_at\"]\n".into())],
                vec![],
            ),
            // 22. cfg(panic = "unwind").
            c(
                "22 cfg(panic)",
                vec![(".cargo/config.toml", "[target.'cfg(panic = \"unwind\")']\nrustflags = [\"--cfg=p_pan\"]\n".into())],
                vec![],
            ),
            // 23. cfg(not(debug_assertions)) must NOT apply.
            c(
                "23 cfg(not(debug_assertions))",
                vec![(".cargo/config.toml", "[target.'cfg(not(debug_assertions))']\nrustflags = [\"--cfg=p_ndbg\"]\n".into())],
                vec![],
            ),
            // 24. cfg(debug_assertions).
            c(
                "24 cfg(debug_assertions)",
                vec![(".cargo/config.toml", "[target.'cfg(debug_assertions)']\nrustflags = [\"--cfg=p_dbg\"]\n".into())],
                vec![],
            ),
            // 25. [build] rustflags array alone.
            c(
                "25 build array",
                vec![(".cargo/config.toml", "[build]\nrustflags = [\"--cfg=p_b\"]\n".into())],
                vec![],
            ),
            // 26. [build] rustflags array in parent + child.
            c(
                "26 build array parent + child",
                vec![
                    ("../.cargo/config.toml", "[build]\nrustflags = [\"--cfg=p_bp\"]\n".into()),
                    (".cargo/config.toml", "[build]\nrustflags = [\"--cfg=p_bc\"]\n".into()),
                ],
                vec![],
            ),
            // 27. [build] rustflags via include.
            c(
                "27 build array via include",
                vec![
                    (".cargo/config.toml", "include = [\"b.toml\"]\n".into()),
                    (".cargo/b.toml", "[build]\nrustflags = [\"--cfg=p_bi\"]\n".into()),
                ],
                vec![],
            ),
            // 28. [target.<host>] rustflags = [] + [build] rustflags = [...] (falls back to build!).
            c(
                "28 empty target array falls back to build",
                vec![(
                    ".cargo/config.toml",
                    format!("[target.{host}]\nrustflags = []\n[build]\nrustflags = [\"--cfg=p_fb\"]\n"),
                )],
                vec![],
            ),
            // 29. [target.<host>] non-empty + [build] (target wins, build ignored!).
            c(
                "29 target overrides build",
                vec![(
                    ".cargo/config.toml",
                    format!("[target.{host}]\nrustflags = [\"--cfg=p_tw\"]\n[build]\nrustflags = [\"--cfg=p_bi\"]\n"),
                )],
                vec![],
            ),
            // 30. Non-matching cfg(not(debug_assertions)) + [build] (falls back to build!).
            c(
                "30 non-matching cfg falls back to build",
                vec![(
                    ".cargo/config.toml",
                    "[target.'cfg(not(debug_assertions))']\nrustflags = [\"--cfg=p_nd\"]\n[build]\nrustflags = [\"--cfg=p_fb2\"]\n".into(),
                )],
                vec![],
            ),
            // 31. CARGO_TARGET_<HOST>_RUSTFLAGS env.
            c(
                "31 CARGO_TARGET_RUSTFLAGS env",
                vec![],
                vec![(host_env_key.clone(), "--cfg=p_et".into())],
            ),
            // 32. CARGO_BUILD_RUSTFLAGS env.
            c(
                "32 CARGO_BUILD_RUSTFLAGS env",
                vec![],
                vec![("CARGO_BUILD_RUSTFLAGS".into(), "--cfg=p_eb".into())],
            ),
            // 33. RUSTFLAGS env overrides config.
            c(
                "33 RUSTFLAGS overrides config",
                vec![(".cargo/config.toml", format!("[target.{host}]\nrustflags = [\"--cfg=p_ignored\"]\n"))],
                vec![("RUSTFLAGS".into(), "--cfg=p_rf".into())],
            ),
            // 34. CARGO_ENCODED_RUSTFLAGS env overrides RUSTFLAGS and config.
            c(
                "34 CARGO_ENCODED_RUSTFLAGS overrides all",
                vec![(".cargo/config.toml", format!("[target.{host}]\nrustflags = [\"--cfg=p_ignored\"]\n"))],
                vec![
                    ("RUSTFLAGS".into(), "--cfg=p_rf_ignored".into()),
                    ("CARGO_ENCODED_RUSTFLAGS".into(), "--cfg=p_enc1\x1f--cfg=p_enc2".into()),
                ],
            ),
            // 35. [build] rustflags = "..." string in project config.
            c(
                "35 build string",
                vec![(".cargo/config.toml", "[build]\nrustflags = \"--cfg=p_bs1 --cfg=p_bs2\"\n".into())],
                vec![],
            ),
            // 36. [build] rustflags = "..." string in parent + child (child replaces parent).
            c(
                "36 build string parent + child",
                vec![
                    ("../.cargo/config.toml", "[build]\nrustflags = \"--cfg=p_bsp\"\n".into()),
                    (".cargo/config.toml", "[build]\nrustflags = \"--cfg=p_bsc\"\n".into()),
                ],
                vec![],
            ),
            // 37. [build] rustflags = "..." string + CARGO_BUILD_RUSTFLAGS env.
            c(
                "37 build string + CARGO_BUILD_RUSTFLAGS",
                vec![(".cargo/config.toml", "[build]\nrustflags = \"--cfg=p_bs\"\n".into())],
                vec![("CARGO_BUILD_RUSTFLAGS".into(), "--cfg=p_eb".into())],
            ),
            // 38. [build] rustflags = "..." string in $CARGO_HOME/config.toml.
            Case {
                name: "38 build string in CARGO_HOME",
                files: vec![],
                cargo_home_config: Some("[build]\nrustflags = \"--cfg=p_home_bs\"\n".into()),
                env: vec![],
            },
            // 39. [build] rustflags = "..." in parent overridden by empty "" in child.
            c(
                "39 build string parent + empty child",
                vec![
                    ("../.cargo/config.toml", "[build]\nrustflags = \"--cfg=p_bsp\"\n".into()),
                    (".cargo/config.toml", "[build]\nrustflags = \"\"\n".into()),
                ],
                vec![],
            ),
        ];

        assert!(cases.len() >= 34);
        let remap_flag = "--remap-path-prefix=/trino-probe-from=/trino-probe-to".to_string();

        for case in &cases {
            let tmp = tempfile::tempdir().unwrap();
            let cargo_home = tmp.path().join("cargo-home");
            std::fs::create_dir_all(&cargo_home).unwrap();
            if let Some(cfg) = &case.cargo_home_config {
                std::fs::write(cargo_home.join("config.toml"), cfg).unwrap();
            }
            let proj = tmp.path().join("outer/proj");
            std::fs::create_dir_all(proj.join("src")).unwrap();
            std::fs::write(
                proj.join("Cargo.toml"),
                "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
            )
            .unwrap();
            std::fs::write(proj.join("src/lib.rs"), "").unwrap();
            for (rel, text) in &case.files {
                let p = proj.join(rel);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            }

            let ch_str = cargo_home.to_string_lossy().into_owned();
            let mut env_pairs: Vec<(String, String)> = vec![("CARGO_HOME".into(), ch_str.clone())];
            env_pairs.extend(case.env.clone());
            let env_fn = |k: &str| {
                env_pairs
                    .iter()
                    .rev()
                    .find(|(key, _)| key == k)
                    .map(|(_, v)| OsString::from(v))
            };

            let mode = plan_mode(
                &proj,
                &host,
                std::slice::from_ref(&remap_flag),
                &env_fn,
                &|| facts.clone(),
            )
            .unwrap_or_else(|e| panic!("{}: unexpected err: {e}", case.name));

            let run_probe = |apply_mode: Option<&RustflagsMode>, tdir: &str| -> Vec<String> {
                let mut cmd = Command::new("cargo");
                // CI sets `CARGO_TERM_COLOR=always`, and color codes would
                // split the `Running` line this test reads.
                cmd.env("CARGO_TERM_COLOR", "never");
                cmd.args(["rustc", "-v", "--lib"])
                    .current_dir(&proj)
                    .env_remove("RUSTFLAGS")
                    .env_remove("CARGO_ENCODED_RUSTFLAGS")
                    .env_remove("CARGO_BUILD_RUSTFLAGS")
                    .env_remove(&host_env_key)
                    .env("CARGO_HOME", &cargo_home)
                    .env("CARGO_TARGET_DIR", tmp.path().join(tdir));
                for (k, v) in &case.env {
                    cmd.env(k, v);
                }
                if let Some(m) = apply_mode {
                    match m {
                        RustflagsMode::EncodedEnv(enc) => {
                            cmd.env("CARGO_ENCODED_RUSTFLAGS", enc)
                                .env_remove("RUSTFLAGS");
                        }
                        RustflagsMode::CargoConfig(spec) => {
                            cmd.args(["--config", spec]);
                        }
                    }
                }
                let out = cmd.output().unwrap();
                let stderr = String::from_utf8_lossy(&out.stderr);
                assert!(
                    out.status.success(),
                    "{} ({apply_mode:?}): cargo failed:\n{stderr}",
                    case.name
                );
                rustc_user_flags(&stderr)
            };

            let base_flags = run_probe(None, "t-base");
            let with_remap = run_probe(Some(&mode), "t-remap");
            assert!(
                with_remap.contains(&remap_flag),
                "{}: remap flag missing in {with_remap:?}",
                case.name
            );
            let without_remap: Vec<String> = with_remap
                .into_iter()
                .filter(|f| f != &remap_flag)
                .collect();
            assert_eq!(
                without_remap, base_flags,
                "{}: user flags or order differed from Cargo!",
                case.name
            );
        }
    }
}
