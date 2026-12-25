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
  head -c 5000 /dev/zero > "{target}/wasm32-unknown-unknown/release/g_web.wasm" ;;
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
