//! `[tuning.*]` in the manifest (issue #184, ADR 0087): a
//! [`trino_scene::tuning`] file, the Rust it is written to and whether a
//! running PC game follows it.
//!
//! ```toml
//! [tuning.enemies]
//! file = "tuning/enemies.tuning.ron"     # under assets/shared/
//! rust = "game/src/enemies_tuning.rs"    # from the project's root
//! live = true                            # the PC reloads it (default false)
//! ```
//!
//! The constants are one for every target, so a table has no per-platform
//! override: a file of its name in `assets/<platform>/` is an error.

use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use trino_scene::tuning::{GENERATED, TUNING_EXT, TuningDef, check_table_name, report};

use crate::manifest::{Manifest, Platform};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TuningDecl {
    /// The `.tuning.ron`, relative to `assets/shared/`.
    pub file: String,
    /// The generated Rust, relative to the project's root.
    pub rust: String,
    /// Also bake a blob for the PC, which `trino_core::tuning::Live` follows.
    #[serde(default)]
    pub live: bool,
    /// Where this tuning table came from (`crate::origin`, issue #403). Read
    /// by tools only: never affects baked bytes or the bake record.
    #[serde(default)]
    pub origin: crate::origin::OriginField,
}

/// A table's file, read.
#[derive(Debug)]
pub struct Loaded {
    pub text: String,
    pub def: TuningDef,
}

/// A relative path with `/` and no way out of its folder.
fn inside(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\\')
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

impl TuningDecl {
    pub fn check(&self, name: &str) -> Result<(), String> {
        check_table_name(name)?;
        if !inside(&self.file) || !self.file.ends_with(TUNING_EXT) {
            return Err(format!(
                "file `{}` is a `*{TUNING_EXT}` under assets/shared/",
                self.file
            ));
        }
        if !inside(&self.rust) || !self.rust.ends_with(".rs") {
            return Err(format!(
                "rust `{}` is a `.rs` under the project's root",
                self.rust
            ));
        }
        Ok(())
    }

    /// The file from the project's root, as messages and the generated code
    /// call it.
    pub fn path(&self) -> String {
        format!("assets/shared/{}", self.file)
    }

    /// The files under `assets/` a bake of it looks at: its own, and the
    /// overrides it refuses.
    pub(crate) fn inputs(&self) -> Vec<String> {
        Platform::ALL
            .iter()
            .map(|p| p.key())
            .chain(["shared"])
            .map(|dir| format!("{dir}/{}", self.file))
            .collect()
    }

    /// Read and check it. An error has a line per problem, each starting
    /// with `<path>:<line>:<column>:`.
    pub fn load(&self, assets_root: &Path) -> Result<Loaded, String> {
        for p in Platform::ALL {
            let over = format!("{}/{}", p.key(), self.file);
            if assets_root.join(&over).exists() {
                return Err(format!(
                    "assets/{over}: a tuning table has no per-platform override (its constants \
                     are one for every target); keep {}",
                    self.path()
                ));
            }
        }
        let path = assets_root.join("shared").join(&self.file);
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let def = TuningDef::from_ron(&text).map_err(|p| report(&self.path(), &p))?;
        Ok(Loaded { text, def })
    }

    /// The generated Rust of the table `name`.
    pub fn code(&self, name: &str, loaded: &Loaded) -> Result<String, String> {
        let up = Path::new(&self.rust).components().count() - 1;
        let include = format!("{}{}", "../".repeat(up), self.path());
        loaded
            .def
            .to_rust(name, &loaded.text, &self.path(), &include)
            .map_err(|e| format!("{}: {e}", self.path()))
    }
}

/// A table whose generated Rust is not what its file says now.
#[derive(Debug)]
pub struct Stale {
    pub name: String,
    pub rust: PathBuf,
    pub code: String,
}

/// What an export left in `rust`: `None` when the file isn't there or is
/// empty, an error when it holds something no export wrote.
fn written(rust: &Path) -> Result<Option<String>, String> {
    // A checkout on Windows may have given it `\r\n`.
    match std::fs::read_to_string(rust).map(|t| t.replace('\r', "")) {
        Ok(t) if t.trim().is_empty() => Ok(None),
        Ok(t) if t.starts_with(GENERATED) => Ok(Some(t)),
        Ok(_) => Err(format!(
            "this file has code of its own (it doesn't start with `{GENERATED}`), and an export \
             would replace it; give the table a file for it alone"
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

/// Check every table of the manifest; the ones whose Rust is out of date.
/// An error has every problem of every file.
pub fn stale(manifest: &Manifest, project: &Path) -> Result<Vec<Stale>, String> {
    let (mut out, mut errors) = (Vec::new(), Vec::new());
    for (name, decl) in &manifest.tuning {
        let code = decl
            .load(&project.join("assets"))
            .and_then(|l| decl.code(name, &l));
        match code {
            Ok(code) => {
                let rust = project.join(&decl.rust);
                let old = match written(&rust) {
                    Ok(old) => old,
                    Err(e) => {
                        errors.push(format!("`tuning/{name}`: {}: {e}", decl.rust));
                        continue;
                    }
                };
                if old.as_ref() != Some(&code) {
                    out.push(Stale {
                        name: name.clone(),
                        rust,
                        code,
                    });
                }
            }
            Err(e) => errors.push(e),
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors.join("\n"))
    }
}

/// Write the Rust that is out of date; the files written. Nothing is written
/// when a table has a problem.
pub fn export(manifest: &Manifest, project: &Path) -> Result<Vec<PathBuf>, String> {
    let mut written = Vec::new();
    for s in stale(manifest, project)? {
        std::fs::write(&s.rust, s.code).map_err(|e| format!("{}: {e}", s.rust.display()))?;
        written.push(s.rust);
    }
    Ok(written)
}

/// The `[tuning.*]` entries of a manifest's text, whatever the rest of it
/// says (`tuning diff` reads old revisions).
pub fn decls(manifest: &str) -> Result<std::collections::BTreeMap<String, TuningDecl>, String> {
    #[derive(Deserialize)]
    struct Only {
        #[serde(default)]
        tuning: std::collections::BTreeMap<String, TuningDecl>,
    }
    toml::from_str::<Only>(manifest)
        .map(|m| m.tuning)
        .map_err(|e| e.to_string())
}
