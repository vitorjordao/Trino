//! Content profiles (issue #201, ADR 0071): a package that ships part of a
//! game — a demo with one level — takes the asset groups `trino.toml` lists:
//!
//! ```toml
//! [package.demo]
//! groups = ["level1"]
//! ```
//!
//! `boot` is always in. An asset whose groups are all outside the list is not
//! baked, nor is a bundle of a group outside it. [`select`] sets the profile
//! for the whole process (`cargo xtask package --profile demo` does, before
//! the bake) and [`Manifest::load`] applies it, so every target's staging
//! sees the same smaller manifest. Without a profile nothing changes.
//!
//! The PC's and the Web's bakes also carry what was left out
//! ([`trino_core::group::LEFT_OUT`]), so a host can name the group a game asks
//! for in vain.

use std::path::Path;
use std::sync::RwLock;

use crate::groups::BOOT;
use crate::manifest::Manifest;

/// The groups a package takes besides `boot`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub groups: Vec<String>,
}

/// What a profile leaves out of a manifest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LeftOut {
    pub groups: Vec<String>,
    /// Logical paths (`models/x`), in bake order.
    pub assets: Vec<String>,
}

impl LeftOut {
    /// Whether the asset `logical` was left out.
    pub fn holds(&self, logical: &str) -> bool {
        self.assets.iter().any(|a| a == logical)
    }
}

static SELECTED: RwLock<Option<Profile>> = RwLock::new(None);

/// The profile every [`Manifest::load`] of this process applies from now on.
pub fn select(profile: Option<Profile>) {
    *SELECTED.write().unwrap_or_else(|e| e.into_inner()) = profile;
}

pub fn selected() -> Option<Profile> {
    SELECTED.read().unwrap_or_else(|e| e.into_inner()).clone()
}

impl Profile {
    fn takes(&self, group: &str) -> bool {
        group == BOOT || self.groups.iter().any(|g| g == group)
    }

    /// Every group the profile names is one of the manifest's.
    pub fn check(&self, manifest: &Manifest) -> Result<(), String> {
        let known = manifest.group_names();
        match self.groups.iter().find(|g| !known.contains(g)) {
            Some(g) => Err(format!(
                "[package.{}] groups: `{g}` is not a group of assets/manifest.toml (it has {})",
                self.name,
                known.join(", ")
            )),
            None => Ok(()),
        }
    }

    pub fn left_out(&self, manifest: &Manifest) -> LeftOut {
        let groups = manifest.group_names();
        LeftOut {
            groups: groups.into_iter().filter(|g| !self.takes(g)).collect(),
            assets: manifest
                .logicals()
                .into_iter()
                .filter(|l| {
                    let of = manifest.bundles_of(l);
                    !of.is_empty() && !of.iter().any(|g| self.takes(g))
                })
                .collect(),
        }
    }

    /// Take what the profile leaves out off `manifest`. An asset that stays
    /// and needs one that goes is an error naming both.
    pub fn apply(&self, manifest: &mut Manifest, assets_root: &Path) -> Result<LeftOut, String> {
        let out = self.left_out(manifest);
        let project = assets_root.parent().unwrap_or(assets_root);
        self.check_needs(manifest, &out, project)?;
        macro_rules! cut {
            ($($section:ident),*) => {$(
                manifest.$section.retain(|name, _| {
                    !out.assets.contains(&format!("{}/{name}", stringify!($section)))
                });
                for decl in manifest.$section.values_mut() {
                    decl.groups.retain(|g| self.takes(g));
                }
            )*};
        }
        cut!(
            sprites, sounds, music, models, fonts, blobs, particles, scenes, luts
        );
        manifest.groups.retain(|name, _| self.takes(name));
        manifest.left_out = out.clone();
        Ok(out)
    }

    fn check_needs(&self, m: &Manifest, out: &LeftOut, project: &Path) -> Result<(), String> {
        let gone = |l: &str| out.holds(l);
        let mut needs: Vec<(String, &str)> = Vec::new();
        for (name, d) in &m.models {
            let me = format!("models/{name}");
            let all = d.texture.iter().chain(d.textures.values());
            for n in all.chain(&d.grading) {
                needs.push((me.clone(), n));
            }
        }
        for (name, d) in &m.sprites {
            for n in d.cvd_icon.iter().chain(&d.grading) {
                needs.push((format!("sprites/{name}"), n));
            }
        }
        if let Some((who, what)) = needs.iter().find(|(who, w)| gone(w) && !gone(who)) {
            return Err(format!(
                "package profile `{}`: `{who}` is in and needs `{what}`, which only {:?} hold: \
                 take one of those groups, or move `{what}` to a group the profile takes",
                self.name,
                m.bundles_of(what)
            ));
        }
        for (name, decl) in &m.scenes {
            if gone(&format!("scenes/{name}")) {
                continue;
            }
            let scene = trino_scene::Scene::load(&project.join(&decl.file))?;
            let missing = crate::groups::scene_groups(&scene);
            if let Some(g) = missing.iter().find(|g| out.groups.contains(g)) {
                return Err(format!(
                    "package profile `{}`: `scenes/{name}` is in and loads the group `{g}`: take \
                     `{g}`, or put the scene in a group the profile leaves out",
                    self.name
                ));
            }
        }
        Ok(())
    }

    /// The [`trino_core::group::LEFT_OUT`] blob: the profile's name, then a
    /// left-out group per line.
    pub fn blob(&self, left: &[String]) -> Vec<u8> {
        let mut text = format!("{}\n", self.name);
        for g in left {
            text.push_str(g);
            text.push('\n');
        }
        text.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOML: &str = r#"
version = 1
[groups.level1]
[groups.level2]
[sprites.logo]
file = "logo.png"
[sprites.shared]
file = "s.png"
groups = ["level1", "level2"]
[sprites.late]
file = "l.png"
groups = ["level2"]
"#;

    fn demo(groups: &[&str]) -> Profile {
        Profile {
            name: "demo".into(),
            groups: groups.iter().map(|g| g.to_string()).collect(),
        }
    }

    #[test]
    fn a_profile_takes_boot_and_its_groups_only() {
        let mut m: Manifest = toml::from_str(TOML).unwrap();
        let out = demo(&["level1"])
            .apply(&mut m, Path::new("assets"))
            .unwrap();
        assert_eq!(out.groups, ["level2"]);
        assert_eq!(out.assets, ["sprites/late"]);
        assert_eq!(m.logicals(), ["sprites/logo", "sprites/shared"]);
        // A shared asset must not bring the other group's bundle back.
        assert_eq!(m.bundles_of("sprites/shared"), ["level1"]);
        assert_eq!(m.group_names(), ["boot", "level1"]);
    }

    #[test]
    fn a_kept_asset_that_needs_a_left_out_one_is_an_error() {
        let text = format!("{TOML}[models.hero]\nfile = \"h.glb\"\ntexture = \"sprites/late\"\n");
        let mut m: Manifest = toml::from_str(&text).unwrap();
        let e = demo(&[]).apply(&mut m, Path::new("assets")).unwrap_err();
        assert!(
            e.contains("models/hero") && e.contains("sprites/late"),
            "{e}"
        );
    }

    #[test]
    fn a_group_nobody_declared_is_an_error() {
        let m: Manifest = toml::from_str(TOML).unwrap();
        let e = demo(&["levle1"]).check(&m).unwrap_err();
        assert!(e.contains("levle1") && e.contains("level1"), "{e}");
        demo(&["level1", "boot"]).check(&m).unwrap();
    }

    #[test]
    fn the_blob_names_what_was_left_out() {
        let p = demo(&["level1"]);
        let blob = p.blob(&["level2".into()]);
        let id = trino_core::GroupId::from_name;
        let find = |g| trino_core::group::left_out(&blob, g);
        assert_eq!(find(id("level2")), Some(("demo", "level2")));
        assert_eq!(find(id("level1")), None);
    }
}
