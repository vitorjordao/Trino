//! `package --profile <name>` (issue #201, ADR 0071): the content profile a
//! package is made with, and the check that nothing outside it got in.
//!
//! The bake itself leaves the other groups out
//! (`trino_asset_pipeline::profile`). [`audit`] doesn't trust it: it reads the
//! packaged files — bundles, packs, index lines and the files named by an
//! asset's id — and names whatever the profile excludes.

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::json;
use trino_asset_pipeline::manifest::Manifest;
use trino_asset_pipeline::profile::{LeftOut, Profile, select};

use super::say;
use crate::project::Project;

/// A profile in force: selected for every bake of this process.
#[derive(Clone, Debug)]
pub struct Active {
    pub name: String,
    pub features: Vec<String>,
    left: LeftOut,
    /// Every group the package may hold.
    groups: Vec<String>,
    /// The left-out assets' names by handle.
    ids: BTreeMap<u32, String>,
}

/// Select `[package.<name>]` of `project` for the bakes to come, and say what
/// it leaves out.
pub fn activate(project: &Project, name: &str, json: bool) -> Result<Active, String> {
    let Some(decl) = project.package_profiles.get(name) else {
        let known: Vec<_> = project.package_profiles.keys().cloned().collect();
        return Err(format!(
            "--profile {name}: trino.toml has no [package.{name}] ({})",
            if known.is_empty() {
                "it declares no profile".into()
            } else {
                format!("it has {}", known.join(", "))
            }
        ));
    };
    if !trino_asset_pipeline::manifest::edit::valid_name(name) {
        return Err(format!(
            "[package.{name}]: names are lowercase letters, digits, `_` and `-` (they go in the \
             package's file name)"
        ));
    }
    let profile = Profile {
        name: name.into(),
        groups: decl.groups.clone(),
    };
    let assets = project.root.join("assets");
    let path = assets.join("manifest.toml");
    let mut manifest = Manifest::load(&path)?;
    profile.check(&manifest)?;
    let active = Active::new(&profile, &mut manifest, &assets, decl.features.clone())?;
    select(Some(profile));
    say(
        json,
        &format!("[package] profile {name}: {}", active.line()),
    );
    for a in active.left.assets.iter().chain(&active.left.derived) {
        say(json, &format!("[package]   left out: {a}"));
    }
    Ok(active)
}

impl Active {
    fn new(
        profile: &Profile,
        manifest: &mut Manifest,
        assets: &Path,
        features: Vec<String>,
    ) -> Result<Active, String> {
        // From the whole manifest, not from what the cut leaves of it: the
        // audit must not learn from what it checks.
        let mut groups = manifest.group_names();
        let left = profile.apply(manifest, assets)?;
        groups.retain(|g| !left.groups.contains(g));
        Ok(Active {
            name: profile.name.clone(),
            features,
            groups,
            ids: left
                .assets
                .iter()
                .chain(&left.derived)
                .map(|l| (trino_core::asset_id(l), l.clone()))
                .collect(),
            left,
        })
    }

    fn line(&self) -> String {
        format!(
            "takes {}; leaves out {} group(s) [{}] and {} asset(s)",
            self.groups.join(", "),
            self.left.groups.len(),
            self.left.groups.join(", "),
            self.left.assets.len()
        )
    }

    pub fn json(&self) -> serde_json::Value {
        json!({
            "name": self.name,
            "groups": self.groups,
            "features": self.features,
            "left_out": { "groups": self.left.groups, "assets": self.left.assets,
                "derived": self.left.derived },
        })
    }

    fn asset(&self, id: u32, file: &str) -> Result<(), String> {
        match self.ids.get(&id) {
            Some(name) => Err(format!(
                "package profile `{}`: {file} holds `{name}`, which the profile leaves out",
                self.name
            )),
            None => Ok(()),
        }
    }

    fn group(&self, group: &str, file: &str) -> Result<(), String> {
        match self.groups.iter().any(|g| g == group) {
            true => Ok(()),
            false => Err(format!(
                "package profile `{}`: {file} holds the group `{group}`, which the profile \
                 leaves out",
                self.name
            )),
        }
    }

    /// Fail when a file under `dir` belongs to a group or an asset the
    /// profile leaves out.
    pub fn audit(&self, dir: &Path) -> Result<(), String> {
        let read = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        for f in read.flatten() {
            let path = f.path();
            if path.is_dir() {
                self.audit(&path)?;
                continue;
            }
            let name = f.file_name().to_string_lossy().into_owned();
            let bytes = || std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()));
            let stem = name.split('.').next().unwrap_or("");
            if stem.len() == 8
                && let Ok(id) = u32::from_str_radix(stem, 16)
            {
                self.asset(id, &name)?;
            }
            if let Some(b) = name.strip_suffix(".tbnd") {
                // `groups/<g>.tbnd`, or `<pack>.<g>.tbnd` beside a Web pack.
                self.group(b.rsplit('.').next().unwrap_or(b), &name)?;
                let bytes = bytes()?;
                let bundle = trino_core::bundle::Bundle::parse(&bytes)
                    .map_err(|e| format!("{name}: {e:?}"))?;
                for e in bundle.entries() {
                    self.asset(e.id, &name)?;
                }
            } else if name.ends_with(".pak") {
                use trino_platform_web::pack;
                for e in pack::parse(&bytes()?)? {
                    match e.kind {
                        pack::Kind::Group => {
                            self.group(&String::from_utf8_lossy(e.bytes), &name)?
                        }
                        _ => self.asset(e.id, &name)?,
                    }
                }
            } else if name == "index.tsv" {
                for line in String::from_utf8_lossy(&bytes()?).lines() {
                    let id = line.split('\t').next().unwrap_or("");
                    if let Ok(id) = u32::from_str_radix(id, 16) {
                        self.asset(id, &name)?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use trino_asset_pipeline::groups::{BundleBuilder, Compression};
    use trino_core::bundle::EntryKind;

    fn active() -> Active {
        let mut m: Manifest = toml::from_str(
            "version = 1\n[groups.level1]\n[groups.level2]\n\
             [sprites.a]\nfile = \"a.png\"\ngroups = [\"level1\"]\n\
             [sprites.b]\nfile = \"b.png\"\ngroups = [\"level2\"]\n",
        )
        .unwrap();
        let p = Profile {
            name: "demo".into(),
            groups: vec!["level1".into()],
        };
        Active::new(&p, &mut m, Path::new("assets"), Vec::new()).unwrap()
    }

    fn bundle(group: &str, asset: &str) -> Vec<u8> {
        let mut b = BundleBuilder::new(group, Compression::None);
        b.add_inline(EntryKind::Blob, trino_core::asset_id(asset), None, b"x");
        b.finish()
    }

    #[test]
    fn a_package_of_the_profile_alone_passes() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("groups")).unwrap();
        let own = bundle("level1", "sprites/a");
        std::fs::write(d.path().join("groups/level1.tbnd"), own).unwrap();
        active().audit(d.path()).unwrap();
    }

    #[test]
    fn whatever_the_profile_leaves_out_is_found_by_name() {
        let id = trino_core::asset_id("sprites/b");
        let pack =
            |kind, id, bytes: &[u8]| trino_platform_web::pack::write(&[(kind, id, bytes.to_vec())]);
        use trino_platform_web::pack::Kind;
        let cases: [(String, Vec<u8>, &str); 6] = [
            (
                "level2.tbnd".into(),
                bundle("level2", "sprites/a"),
                "`level2`",
            ),
            (
                "trino.level2.tbnd".into(),
                bundle("level2", "sprites/a"),
                "`level2`",
            ),
            (
                "level1.tbnd".into(),
                bundle("level1", "sprites/b"),
                "`sprites/b`",
            ),
            (format!("{id:08x}.sprite"), b"x".to_vec(), "`sprites/b`"),
            (
                "trino.pak".into(),
                pack(Kind::Blob, id, b"x"),
                "`sprites/b`",
            ),
            (
                "index.tsv".into(),
                format!("{id:08x}\tsprite\tx\n").into(),
                "`sprites/b`",
            ),
        ];
        for (file, bytes, what) in cases {
            let d = tempfile::tempdir().unwrap();
            std::fs::write(d.path().join(&file), bytes).unwrap();
            let e = active().audit(d.path()).unwrap_err();
            assert!(e.contains(what) && e.contains("demo"), "{file}: {e}");
        }
    }
}
