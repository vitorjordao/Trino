//! `cargo xtask package` through the real binary with a stand-in toolchain:
//! a project of two crates that never compile, and shell scripts as `cargo`,
//! `rustup`, `wasm-bindgen` and `wasm-opt`. Seconds instead of the minutes of
//! a real package (which `package_cli.rs` and CI's `package` job make), so
//! what the command does around the compiler is tested on every run. The bake,
//! the page, the zip and the report are the real ones.
#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const TOML: &str = r#"
[project]
name = "g"
title = "G"
platforms = ["pc", "web", "3ds"]
[3ds]
package = "g-3ds"
bin = "g"
[web]
template = "page.html"
"#;

/// Two groups; the profile `demo` takes the first.
const TWO_GROUPS: &str = r#"version = 1
[groups.level1]
[groups.level2]
[sprites.logo]
file = "logo.png"
[sprites.early]
file = "early.png"
groups = ["level1"]
[sprites.late]
file = "late.png"
groups = ["level2"]
"#;
const PROFILE: &str = "[package.demo]\ngroups = [\"level1\"]\nfeatures = [\"demo\"]\n";

const MANIFEST: &str = "version = 1\n[sprites.logo]\nfile = \"logo.png\"\n";

struct Fake {
    dir: tempfile::TempDir,
}

impl Fake {
    fn new() -> Fake {
        let f = Fake {
            dir: tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap(),
        };
        f.write("trino.toml", TOML);
        f.write(
            "page.html",
            "{{TITLE}} {{CANVAS_ID}} wasm={{WASM_BYTES}} pack={{PACK_BYTES}}",
        );
        f.write("assets/manifest.toml", MANIFEST);
        f.png("logo");
        let target = f.path("target");
        let target = target.display();
        // Every tool talks on stdout, as real ones may.
        f.tool(
            "cargo",
            &format!(
                r#"echo "$@" >> "{target}/cargo.log"
printf '%s\n' "$CARGO_ENCODED_RUSTFLAGS" > "{target}/last-encoded-rustflags"
printf '%s\n' "$RUSTFLAGS" > "{target}/last-rustflags"
printf '%s\n' "$TRINO_PACKAGED" > "{target}/last-packaged"
case "$1" in
metadata) cat <<'END'
{{"packages":[
 {{"name":"g-web","version":"1.2.3","features":{{"demo":[]}},"targets":[{{"kind":["cdylib"],"name":"g_web"}}]}},
 {{"name":"g-pc","version":"1.2.3","features":{{"demo":[]}},"targets":[{{"kind":["bin"],"name":"g"}}]}}],
 "target_directory":"{target}"}}
END
;;
build) echo "cargo chatter"
  mkdir -p "{target}/wasm32-unknown-unknown/release"
  mkdir -p "{target}/wasm32-unknown-unknown/debug"
  head -c 5000 /dev/zero > "{target}/wasm32-unknown-unknown/release/g_web.wasm"
  head -c 5000 /dev/zero > "{target}/wasm32-unknown-unknown/debug/g_web.wasm" ;;
rustc) echo "cargo chatter"
  mkdir -p "{target}/dist"; echo exe > "{target}/dist/g"
  [ -z "$FAKE_STRAY" ] || {{ d="{target}/package/linux/game/g/assets/pc"; mkdir -p "$d"; echo x > "$d/$FAKE_STRAY"; }} ;;
esac"#
            ),
        );
        f.tool(
            "rustup",
            r#"[ "$2" = add ] && echo "rustup chatter"; exit 0"#,
        );
        f.tool(
            "wasm-bindgen",
            &format!(
                r#"if [ "$1" = --version ]; then echo "wasm-bindgen {}"; exit; fi
echo "bindgen chatter"
while [ $# -gt 0 ]; do [ "$1" = --out-dir ] && out="$2"; last="$1"; shift; done
echo js > "$out/trino.js"; cp "$last" "$out/trino_bg.wasm"
[ -z "$FAKE_STRAY" ] || echo x > "$out/$FAKE_STRAY""#,
                bindgen_version()
            ),
        );
        // Four fifths of the module, the way Binaryen is called.
        f.tool(
            "wasm-opt",
            r#"[ "$1" = --version ] && exit 0
while [ $# -gt 0 ]; do [ "$1" = -o ] && { out="$2"; shift; }; last="$1"; shift; done
head -c 4000 "$last" > "$out""#,
        );
        f
    }

    /// [`TWO_GROUPS`], and `more` at the end of the manifest.
    fn two_groups(more: &str) -> Fake {
        let f = Fake::new();
        f.write("trino.toml", format!("{TOML}{PROFILE}"));
        f.write("assets/manifest.toml", format!("{TWO_GROUPS}{more}"));
        f.png("early");
        f.png("late");
        f
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn write(&self, rel: &str, text: impl AsRef<[u8]>) {
        let p = self.path(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn png(&self, name: &str) {
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, 4, 4);
        e.set_color(png::ColorType::Rgba);
        let mut w = e.write_header().unwrap();
        w.write_image_data(&[200; 64]).unwrap();
        w.finish().unwrap();
        self.write(&format!("assets/shared/{name}.png"), out);
    }

    fn tool(&self, name: &str, body: &str) {
        let rel = format!("tools/{name}");
        self.write(&rel, format!("#!/bin/sh\n{body}\n"));
        let mode = std::fs::Permissions::from_mode(0o755);
        std::fs::set_permissions(self.path(&rel), mode).unwrap();
        std::fs::create_dir_all(self.path("target")).unwrap();
    }

    fn package(&self, args: &[&str], stray: &str) -> Output {
        let path = std::env::var("PATH").unwrap();
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .arg("package")
            .args(args)
            .arg("--project")
            .arg(self.dir.path())
            .env("PATH", format!("{}:{path}", self.path("tools").display()))
            .env("CARGO", self.path("tools/cargo"))
            .env("TRINO_WASM_BINDGEN", self.path("tools/wasm-bindgen"))
            .env("TRINO_WASM_OPT", self.path("tools/wasm-opt"))
            .env("FAKE_STRAY", stray)
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("TRINO_PROJECT")
            .output()
            .expect("spawn xtask")
    }
}

impl Fake {
    fn cargo_log(&self) -> String {
        std::fs::read_to_string(self.path("target/cargo.log")).unwrap_or_default()
    }
}

fn bindgen_version() -> String {
    let lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.lock");
    let lock = std::fs::read_to_string(lock).unwrap();
    let at = lock.split("name = \"wasm-bindgen\"").nth(1).unwrap();
    at.split('"').nth(1).unwrap().to_string()
}

/// The whole of stdout, as the one JSON value it must be.
fn json(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is not JSON alone ({e}):\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    })
}

#[test]
fn json_prints_the_report_alone_whatever_the_tools_say() {
    let f = Fake::new();
    let o = f.package(&["web", "--json"], "");
    let r = json(&o);
    assert!(o.status.success(), "{r:#}");
    assert_eq!(r["version"], "1.2.3");
    let said = String::from_utf8_lossy(&o.stderr);
    for line in [
        "adding the wasm32-unknown-unknown target",
        "rustup chatter",
        "cargo chatter",
        "bindgen chatter",
    ] {
        assert!(said.contains(line), "no `{line}` on stderr:\n{said}");
    }
    let left = std::fs::read_dir(f.path("target")).unwrap().flatten();
    for file in left {
        let name = file.file_name().to_string_lossy().into_owned();
        assert!(!name.starts_with("package-report"), "{name} left behind");
    }

    // Failures too, on every target.
    f.write("page.html", "no markers");
    let o = f.package(&["web", "--json"], "");
    assert!(!o.status.success());
    assert!(json(&o)["error"].as_str().unwrap().contains("{{TITLE}}"));
    f.tool("cargo", "echo 'cargo chatter'; exit 1");
    for target in [&["pc", "--json"][..], &["3ds", "--cia", "--json"]] {
        let o = f.package(target, "");
        assert!(!o.status.success());
        assert!(json(&o)["error"].is_string(), "{target:?}");
    }
}

#[test]
fn the_page_has_the_size_of_the_module_players_get() {
    let f = Fake::new();
    let o = f.package(&["web", "--json"], "");
    let r = json(&o);
    assert!(o.status.success(), "{r:#}");
    assert_eq!(r["wasm_opt"]["before"], 5000, "{r:#}");
    let files = r["files"].as_array().unwrap();
    let wasm = files.iter().find(|f| f["path"] == "trino.wasm").unwrap();
    assert_eq!(wasm["bytes"], 4000);
    let page = Path::new(r["folder"].as_str().unwrap()).join("index.html");
    let page = std::fs::read_to_string(page).unwrap();
    assert!(page.contains("wasm=4000 "), "{page}");
}

#[test]
fn nothing_of_an_older_build_is_in_the_package() {
    let f = Fake::new();
    f.write("target/package/web/old.txt", "x");
    f.write("target/package/web/assets/trino.gone.tbnd", "x");
    let o = f.package(&["web", "--json"], "");
    let r = json(&o);
    assert!(o.status.success(), "{r:#}");
    let files = r["files"].as_array().unwrap();
    let old = files.iter().find(|f| {
        let path = f["path"].as_str().unwrap();
        path == "old.txt" || path.contains("gone")
    });
    assert_eq!(old, None);
}

/// The error of a `--profile demo` package, which must not have built.
fn refused(f: &Fake, target: &str, stray: &str) -> String {
    let o = f.package(&[target, "--profile", "demo", "--json"], stray);
    let r = json(&o);
    assert!(!o.status.success(), "{target} was packaged: {r:#}");
    let zips = std::fs::read_dir(f.path("dist")).into_iter().flatten();
    assert_eq!(zips.count(), 0, "{target}: refused, and left a package");
    r["error"].as_str().unwrap().to_string()
}

#[test]
fn a_profile_missing_what_stays_is_refused() {
    let f = Fake::two_groups("");
    f.write(
        "ui/title.ui.ron",
        "(version: 1, name: \"title\", root: (kind: Stack(), children: [\
         (kind: Image(sprite: \"sprites/late\"))]))",
    );
    for target in ["web", "pc"] {
        let e = refused(&f, target, "");
        assert!(
            e.contains("`demo`") && e.contains("`ui/title`") && e.contains("`sprites/late`"),
            "{target}: {e}"
        );
    }

    // A scene that stays loads a group that goes.
    let f = Fake::two_groups("[scenes.hall]\nfile = \"scenes/hall.scene.ron\"\n");
    f.write(
        "scenes/hall.scene.ron",
        "(version: 6, name: \"hall\", requires: [\"boot\", \"level2\"], entities: [])",
    );
    for target in ["web", "pc"] {
        let e = refused(&f, target, "");
        assert!(
            e.contains("`scenes/hall`") && e.contains("`level2`"),
            "{target}: {e}"
        );
    }
    assert!(!f.cargo_log().contains("build"), "{}", f.cargo_log());
}

/// The packaged files are read back whatever the bake did: here the stand-in
/// tools drop a left-out sprite among them.
#[test]
fn a_stray_left_out_asset_in_the_package_is_refused() {
    let f = Fake::two_groups("");
    let stray = format!("{:08x}.sprite", trino_core::asset_id("sprites/late"));
    for target in ["web", "pc"] {
        let e = refused(&f, target, &stray);
        assert!(
            e.contains("`demo`") && e.contains("holds `sprites/late`"),
            "{target}: {e}"
        );
    }
}

/// The value of `--features` in the one compile of `log`.
fn built_with(log: &str) -> Vec<&str> {
    let build = log
        .lines()
        .find(|l| l.starts_with("build") || l.starts_with("rustc"))
        .expect(log);
    let mut args = build.split(' ').skip_while(|a| *a != "--features");
    args.nth(1).unwrap_or_default().split(',').collect()
}

#[test]
fn a_profile_cuts_its_groups_and_builds_with_its_features() {
    let f = Fake::two_groups("");
    let cut = |dir: &Path| {
        let mut files = Vec::new();
        names(dir, &mut files);
        let has = |g: &str| files.iter().any(|n| n.ends_with(&format!("{g}.tbnd")));
        assert!(has("level1") && !has("level2"), "{files:?}");
    };
    let o = f.package(&["web", "--profile", "demo", "--json"], "");
    let r = json(&o);
    assert!(o.status.success(), "{r:#}");
    let left = &r["profile"]["left_out"];
    assert_eq!(left["groups"], serde_json::json!(["level2"]), "{r:#}");
    assert_eq!(left["assets"], serde_json::json!(["sprites/late"]));
    let log = f.cargo_log();
    assert!(built_with(&log).contains(&"g-web/demo"), "{log}");
    cut(Path::new(r["folder"].as_str().unwrap()));

    // Up to the check of the packaged files: an AppImage needs mksquashfs
    // and a download.
    let f = Fake::two_groups("");
    let stray = format!("{:08x}.sprite", trino_core::asset_id("sprites/late"));
    refused(&f, "pc", &stray);
    let log = f.cargo_log();
    assert!(built_with(&log).contains(&"demo"), "{log}");
    cut(&f.path("target/package/linux/game"));
}

fn names(dir: &Path, out: &mut Vec<String>) {
    for f in std::fs::read_dir(dir).unwrap().flatten() {
        match f.path().is_dir() {
            true => names(&f.path(), out),
            false => out.push(f.file_name().to_string_lossy().into_owned()),
        }
    }
}

fn rel_paths(root: &Path, dir: &Path, out: &mut Vec<String>) {
    for f in std::fs::read_dir(dir).unwrap().flatten() {
        let p = f.path();
        if p.is_dir() {
            rel_paths(root, &p, out);
        } else {
            out.push(
                p.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/"),
            );
        }
    }
}

#[test]
fn package_passes_remap_flags_and_preserves_cargo_config_rustflags() {
    let f = Fake::new();
    let host_triple = {
        let out = Command::new("rustc").arg("-vV").output().unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .find_map(|l| l.strip_prefix("host:").map(|s| s.trim().to_string()))
            .unwrap()
    };
    f.write(
        ".cargo/config.toml",
        format!(
            "[target.wasm32-unknown-unknown]\n\
             rustflags = [\"--cfg=keep_wasm_from_config\"]\n\
             [target.{host_triple}]\n\
             rustflags = [\"--cfg=keep_pc_from_config\"]\n"
        ),
    );
    let engine = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .unwrap();
    let proj = f.dir.path().canonicalize().unwrap();

    // 1. `package web` without env RUSTFLAGS passes `--config target."cfg(not(any()))".rustflags=[...]`
    //    so Cargo merges `.cargo/config.toml` natively, and leaves CARGO_ENCODED_RUSTFLAGS unset.
    let o = f.package(&["web", "--json"], "");
    assert!(o.status.success(), "{}", json(&o));
    let log = f.cargo_log();
    let build_line = log.lines().find(|l| l.starts_with("build ")).expect(&log);
    assert!(
        build_line.contains("target.\"cfg(not(any()))\".rustflags=["),
        "expected Cargo --config target remap: {build_line}"
    );
    assert!(
        build_line.contains(&format!("--remap-path-prefix={}=.", proj.display())),
        "project root not remapped: {build_line}"
    );
    assert!(
        build_line.contains(&format!("--remap-path-prefix={}=trino", engine.display())),
        "engine root not remapped: {build_line}"
    );
    assert!(
        build_line.contains("=cargo") && build_line.contains("=rustup"),
        "cargo/rustup not remapped: {build_line}"
    );
    assert_eq!(
        std::fs::read_to_string(f.path("target/last-encoded-rustflags"))
            .unwrap()
            .trim(),
        "",
        "CARGO_ENCODED_RUSTFLAGS should not be set when no env RUSTFLAGS is present"
    );

    // 2. When RUSTFLAGS IS set in env, `package web` merges it into CARGO_ENCODED_RUSTFLAGS
    //    and unsets RUSTFLAGS.
    let path = std::env::var("PATH").unwrap();
    let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["package", "web", "--json", "--project"])
        .arg(f.dir.path())
        .env("PATH", format!("{}:{path}", f.path("tools").display()))
        .env("CARGO", f.path("tools/cargo"))
        .env("TRINO_WASM_BINDGEN", f.path("tools/wasm-bindgen"))
        .env("TRINO_WASM_OPT", f.path("tools/wasm-opt"))
        .env("RUSTFLAGS", "--cfg=from_env_rf")
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("TRINO_PROJECT")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", json(&o));
    let encoded = std::fs::read_to_string(f.path("target/last-encoded-rustflags")).unwrap();
    let flags: Vec<&str> = encoded.trim_end_matches('\n').split('\x1f').collect();
    assert!(flags.contains(&"--cfg=from_env_rf"), "{flags:?}");
    assert!(
        flags
            .iter()
            .any(|fl| *fl == format!("--remap-path-prefix={}=.", proj.display())),
        "{flags:?}"
    );
    assert_eq!(
        std::fs::read_to_string(f.path("target/last-rustflags"))
            .unwrap()
            .trim(),
        ""
    );

    // 3. `build web` (dev, without --release) does NOT inject remap flags.
    let _ = std::fs::remove_file(f.path("target/cargo.log"));
    let o = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["build", "web", "--project"])
        .arg(f.dir.path())
        .env("PATH", format!("{}:{path}", f.path("tools").display()))
        .env("CARGO", f.path("tools/cargo"))
        .env("TRINO_WASM_BINDGEN", f.path("tools/wasm-bindgen"))
        .env_remove("CARGO_ENCODED_RUSTFLAGS")
        .env_remove("RUSTFLAGS")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("TRINO_PROJECT")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(!f.cargo_log().contains("--remap-path-prefix="));
    assert_eq!(
        std::fs::read_to_string(f.path("target/last-encoded-rustflags"))
            .unwrap()
            .trim(),
        "",
        "dev build web should not inject remap rustflags"
    );

    // 4. `package pc`: passes `--config target."cfg(not(any()))".rustflags=[...]` and TRINO_PACKAGED=1.
    let _ = std::fs::remove_file(f.path("target/cargo.log"));
    let _ = f.package(&["pc", "--json"], "");
    let log = f.cargo_log();
    let rustc_line = log.lines().find(|l| l.starts_with("rustc ")).expect(&log);
    assert!(
        rustc_line.contains("target.\"cfg(not(any()))\".rustflags=[")
            && rustc_line.contains(&format!("--remap-path-prefix={}=.", proj.display())),
        "{rustc_line}"
    );
    assert_eq!(
        std::fs::read_to_string(f.path("target/last-packaged"))
            .unwrap()
            .trim(),
        "1"
    );
}

#[test]
fn package_refuses_binary_that_still_leaks_build_paths() {
    let f = Fake::new();
    let proj = f.dir.path().display().to_string();
    let target = f.path("target");
    let target = target.display();
    f.tool(
        "cargo",
        &format!(
            r#"case "$1" in
metadata) cat <<'END'
{{"packages":[
 {{"name":"g-web","version":"1.2.3","features":{{}},"targets":[{{"kind":["cdylib"],"name":"g_web"}}]}},
 {{"name":"g-pc","version":"1.2.3","features":{{}},"targets":[{{"kind":["bin"],"name":"g"}}]}}],
 "target_directory":"{target}"}}
END
;;
build) mkdir -p "{target}/wasm32-unknown-unknown/release"
  printf 'leaked %s/web\n' "{proj}" > "{target}/wasm32-unknown-unknown/release/g_web.wasm" ;;
rustc) mkdir -p "{target}/dist"
  printf 'leaked %s/pc\n' "{proj}" > "{target}/dist/g" ;;
esac"#
        ),
    );
    for target_kind in ["pc", "web"] {
        let o = f.package(&[target_kind, "--json"], "");
        assert!(
            !o.status.success(),
            "{target_kind} should refuse leaked binary"
        );
        let err = json(&o)["error"].as_str().unwrap().to_string();
        assert!(
            err.contains(&proj) && err.contains("trino_runner_pc::project_root!()"),
            "{target_kind}: {err}"
        );
    }
}

#[test]
fn pc_and_web_packages_hold_only_platform_assets() {
    let f = Fake::new();
    // Explicitly `platforms = ["pc", "web"]` — and a manifest with sprites
    // whose default 3DS format is ETC1 (not RGBA8), a graded model and a group.
    f.write(
        "trino.toml",
        "[project]\nname = \"g\"\ntitle = \"G\"\nplatforms = [\"pc\", \"web\"]\n\
         [web]\ntemplate = \"page.html\"\n",
    );
    // 8^3 LUT strip PNG (64x8) for model grading.
    let mut lut = Vec::new();
    {
        let mut e = png::Encoder::new(&mut lut, 64, 8);
        e.set_color(png::ColorType::Rgba);
        let mut w = e.write_header().unwrap();
        let px = vec![128u8; 64 * 8 * 4];
        w.write_image_data(&px).unwrap();
        w.finish().unwrap();
    }
    f.write("assets/shared/warm.png", lut);
    f.write(
        "assets/shared/cube.prim.ron",
        "(shape: Box(size: (1.0, 1.0, 1.0)))",
    );
    f.png("grouped");
    f.png("shared_two");
    f.write(
        "assets/manifest.toml",
        "version = 1\n\
         [groups.level1]\n\
         [groups.level2]\n\
         [luts.warm]\nfile = \"warm.png\"\n\
         [sprites.logo]\nfile = \"logo.png\"\nformats = { n64 = \"CI4\", 3ds = \"ETC1\" }\n\
         [sprites.grouped]\nfile = \"grouped.png\"\nformats = { n64 = \"CI4\", 3ds = \"ETC1\" }\ngroups = [\"level1\"]\n\
         [sprites.shared_two]\nfile = \"shared_two.png\"\nformats = { n64 = \"CI4\", 3ds = \"ETC1\" }\ngroups = [\"level1\", \"level2\"]\n\
         [models.cube]\nfile = \"cube.prim.ron\"\ngrading = \"luts/warm\"\n\
         [models.grouped_cube]\nfile = \"cube.prim.ron\"\ngrading = \"luts/warm\"\ngroups = [\"level1\"]\n",
    );

    // PC package: bake + audit runs before AppImage (on Linux without
    // mksquashfs, only AppImage creation fails — never the bake or audit).
    let o = f.package(&["pc", "--json"], "");
    if !o.status.success() {
        let err = json(&o)["error"].as_str().unwrap_or("").to_string();
        assert!(
            err.contains("mksquashfs") || err.contains("download"),
            "unexpected package pc failure before AppImage: {err}"
        );
    }
    let assets_pc = f.path("target/package/linux/game/g/assets/pc");
    let mut files = Vec::new();
    rel_paths(&assets_pc, &assets_pc, &mut files);
    assert!(!files.is_empty());
    let allowed = [
        "toml", "sprite", "bc", "model", "sound", "mixer", "font", "blob", "tbnd",
    ];
    for rel in &files {
        assert!(
            !rel.ends_with(".3ds.sprite"),
            "3DS preview in PC package: {rel}"
        );
        assert!(
            !rel.ends_with(".graded.model"),
            "graded model in PC package: {rel}"
        );
        assert!(
            !rel.ends_with(".t3x") && !rel.ends_with(".wav64") && !rel.ends_with(".ktx2"),
            "{rel}"
        );
        let ext = Path::new(rel)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("");
        assert!(
            allowed.contains(&ext),
            "unexpected PC package extension `{ext}` in {rel}"
        );
    }
    // Grouped assets (including one shared by two non-boot groups) are only
    // in `groups/*.tbnd`, never duplicated loose.
    for name in ["sprites/grouped", "sprites/shared_two"] {
        let id_hex = format!("{:08x}", trino_core::asset_id(name));
        assert!(
            !files.iter().any(|p| p.starts_with(&id_hex)),
            "grouped sprite `{name}` duplicated loose: {files:?}"
        );
    }
    let shared_id = trino_core::asset_id("sprites/shared_two");
    for g in ["level1", "level2"] {
        let bytes = std::fs::read(assets_pc.join(format!("groups/{g}.tbnd"))).unwrap();
        let b = trino_core::bundle::Bundle::parse(&bytes).unwrap();
        assert!(
            b.entries().any(|e| e.id == shared_id),
            "`sprites/shared_two` missing from `{g}.tbnd`"
        );
    }
    let index = std::fs::read_to_string(assets_pc.join("index.toml")).unwrap();
    assert!(!index.contains("preview_3ds ="), "{index}");
    assert!(!index.contains("graded ="), "{index}");
    assert!(!index.contains("n64_format ="), "{index}");
    let bundle_bytes = std::fs::read(assets_pc.join("groups/level1.tbnd")).unwrap();
    let bundle = trino_core::bundle::Bundle::parse(&bundle_bytes).unwrap();
    for e in bundle.entries() {
        assert_ne!(e.kind, trino_core::bundle::EntryKind::SpritePreview3ds);
        assert_ne!(e.kind, trino_core::bundle::EntryKind::ModelGraded);
    }

    // Stray 3DS file planted in assets/pc is refused by `package pc`.
    let o = f.package(&["pc", "--json"], "deadbeef.3ds.sprite");
    assert!(!o.status.success());
    assert!(
        json(&o)["error"]
            .as_str()
            .unwrap()
            .contains("deadbeef.3ds.sprite")
    );

    // Web package: only `.pak` and `.tbnd` in `assets/`, no console files anywhere.
    let o = f.package(&["web", "--json"], "");
    let r = json(&o);
    assert!(o.status.success(), "{r:#}");
    let web_dir = Path::new(r["folder"].as_str().unwrap());
    let mut web_files = Vec::new();
    rel_paths(web_dir, web_dir, &mut web_files);
    for rel in &web_files {
        assert!(
            !rel.ends_with(".3ds.sprite")
                && !rel.ends_with(".graded.model")
                && !rel.ends_with(".t3x"),
            "{rel}"
        );
        if rel.starts_with("assets/") {
            let ext = Path::new(rel)
                .extension()
                .and_then(|e| e.to_str())
                .unwrap_or("");
            assert!(ext == "pak" || ext == "tbnd", "unexpected web asset {rel}");
        }
    }
    let o = f.package(&["web", "--json"], "deadbeef.t3x");
    assert!(!o.status.success());
    assert!(json(&o)["error"].as_str().unwrap().contains("deadbeef.t3x"));
}

/// Issue #309: the report says what each kind of asset weighs, and the kinds
/// add up to the zip; each texture is in the package once.
#[test]
fn the_report_says_what_each_kind_weighs() {
    let f = Fake::two_groups("");
    // The smallest of a 4x4 picture is its pixels: ask for the blocks.
    let formats = "formats = { web = \"KTX2-ETC1S\", pc = \"BC1\" }\n";
    let manifest = TWO_GROUPS.replace(".png\"\n", &format!(".png\"\n{formats}"));
    f.write("assets/manifest.toml", manifest);
    let kinds = |r: &serde_json::Value| -> Vec<(String, u64, u64, u64)> {
        let n = |k: &serde_json::Value, key: &str| k[key].as_u64().unwrap();
        let of = |k: &serde_json::Value| {
            let kind = k["kind"].as_str().unwrap().to_string();
            (kind, n(k, "count"), n(k, "bytes"), n(k, "zipped"))
        };
        r["kinds"].as_array().unwrap().iter().map(of).collect()
    };
    let textures = |all: &[(String, u64, u64, u64)]| -> Vec<(String, u64)> {
        let of_textures = all.iter().filter(|k| k.0.starts_with("textures"));
        of_textures.map(|k| (k.0.clone(), k.1)).collect()
    };

    let o = f.package(&["web", "--json"], "");
    let r = json(&o);
    assert!(o.status.success(), "{r:#}");
    let web = kinds(&r);
    let files = r["files"].as_array().unwrap();
    let sum = |key: &str| -> u64 { files.iter().map(|f| f[key].as_u64().unwrap()).sum() };
    assert_eq!(web.iter().map(|k| k.2).sum::<u64>(), sum("bytes"));
    assert_eq!(web.iter().map(|k| k.3).sum::<u64>(), sum("zipped"));
    assert_eq!(textures(&web), [("textures (KTX2)".to_string(), 3)]);
    let said = String::from_utf8_lossy(&o.stderr);
    assert!(said.contains("what the zip holds"), "{said}");

    let o = f.package(&["pc", "--json"], "");
    let r = json(&o);
    if !o.status.success() {
        let err = r["error"].as_str().unwrap_or("");
        assert!(
            err.contains("mksquashfs") || err.contains("download"),
            "{err}"
        );
        eprintln!("no AppImage tool here: the PC half is skipped ({err})");
        return;
    }
    assert_eq!(
        textures(&kinds(&r)),
        [("textures (BC)".to_string(), 3)],
        "{r:#}"
    );
}

/// The project's own files may be named like the packager's, in a folder of
/// that name: they are counted whole, never opened.
#[test]
fn the_projects_own_files_are_not_read_as_assets() {
    let f = Fake::new();
    f.write("trino.toml", format!("{TOML}files = \"web/files\"\n"));
    f.write("web/files/demo/assets/data.pak", "PACK, of another tool");
    f.write("web/files/demo/assets/data.tbnd", "not a bundle");
    f.write("web/files/demo/assets/data.sound", "not a sound");
    let o = f.package(&["web", "--json"], "");
    let r = json(&o);
    assert!(o.status.success(), "{r:#}");
    let files = r["files"].as_array().unwrap();
    let kinds = r["kinds"].as_array().unwrap();
    let program = kinds.iter().find(|k| k["kind"] == "program").unwrap();
    // All but the pack.
    assert_eq!(program["count"], files.len() - 1, "{r:#}");
    assert!(kinds.iter().all(|k| k["kind"] != "sounds"), "{r:#}");
}
