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
use trino_scene::ui::Kind;

use crate::manifest::{Manifest, Platform};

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
    /// What the bake makes from those and the manifest doesn't list: a
    /// model's collision mesh (`collision/x`), its graphs (`anim/x`), its
    /// faces (`face/x`) and the stories that show or play one of them
    /// (`stories/x`).
    pub derived: Vec<String>,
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

    /// `project` is the folder of `assets/`: the animation graphs are read.
    pub fn left_out(&self, manifest: &Manifest, project: &Path) -> LeftOut {
        let groups = manifest.group_names();
        let assets: Vec<String> = manifest
            .logicals()
            .into_iter()
            .filter(|l| {
                let of = manifest.bundles_of(l);
                !of.is_empty() && !of.iter().any(|g| self.takes(g))
            })
            .collect();
        let mut derived: Vec<String> = manifest
            .models
            .iter()
            .filter(|(_, d)| d.collision.is_some())
            .map(|(name, _)| format!("models/{name}"))
            .filter(|m| assets.contains(m))
            .map(|m| trino_scene::collision_blob_path(&m))
            .collect();
        for (name, path) in trino_scene::anim::graph_files(project) {
            // One that doesn't parse is the bake's to report.
            if let Ok(def) = trino_scene::anim::AnimGraphDef::load(&path)
                && assets.contains(&def.model_path())
            {
                derived.push(trino_scene::anim::blob_path(&name));
            }
        }
        for (name, path) in trino_scene::face::face_files(project) {
            if let Ok(def) = trino_scene::face::FaceDef::load(&path)
                && assets.contains(&def.model_path())
            {
                derived.push(trino_scene::face::blob_path(&name));
            }
        }
        for path in trino_scene::story::story_files(project) {
            if let Ok(def) = trino_scene::story::StoryDef::load(&path)
                && crate::story::names_any(&def, &assets)
            {
                derived.push(trino_scene::story::blob_path(&def.name));
            }
        }
        LeftOut {
            groups: groups.into_iter().filter(|g| !self.takes(g)).collect(),
            assets,
            derived,
        }
    }

    /// Take what the profile leaves out off `manifest`. An asset that stays
    /// and needs one that goes is an error naming both.
    pub fn apply(&self, manifest: &mut Manifest, assets_root: &Path) -> Result<LeftOut, String> {
        let project = assets_root.parent().unwrap_or(assets_root);
        let out = self.left_out(manifest, project);
        self.check_needs(manifest, &out, assets_root, project)?;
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

    /// What the project's files say one asset needs of another
    /// (docs/SHIPPING.md lists it, and what can't be seen: names in code).
    fn check_needs(
        &self,
        m: &Manifest,
        out: &LeftOut,
        assets_root: &Path,
        project: &Path,
    ) -> Result<(), String> {
        let gone = |l: &str| out.holds(l);
        let mut needs: Vec<(String, String)> = Vec::new();
        for (name, d) in &m.models {
            let me = format!("models/{name}");
            let all = d.texture.iter().chain(d.textures.values());
            for n in all.chain(&d.grading) {
                needs.push((me.clone(), n.clone()));
            }
            for (_, _, n) in d.maps.values().flat_map(|m| m.each()) {
                needs.push((me.clone(), n.to_string()));
            }
            for e in d.events.values().flatten() {
                if let Some(sound) = e.name.strip_prefix("sfx:") {
                    needs.push((me.clone(), format!("sounds/{sound}")));
                }
            }
        }
        for (name, d) in &m.models {
            if let Some(p) = &d.palette {
                needs.push((format!("models/{name}"), p.clone()));
            }
        }
        // A palette has no group, so it is in every package: its textures
        // must be too.
        for (name, decl) in &m.palettes {
            // A file that doesn't read or parse is the bake's to report.
            let def = std::fs::read_to_string(assets_root.join(&decl.file))
                .ok()
                .and_then(|t| trino_scene::palette::PaletteDef::from_ron(&t).ok());
            if let Some(def) = def {
                let me = format!("surfaces/{name}");
                for sprite in def.entry_sprites().chain(def.dirt.as_deref()) {
                    needs.push((me.clone(), sprite.to_string()));
                }
            }
        }
        for (name, d) in &m.sprites {
            for n in d.cvd_icon.iter().chain(&d.grading) {
                needs.push((format!("sprites/{name}"), n.clone()));
            }
        }
        for (name, d) in &m.particles {
            for platform in Platform::ALL {
                // A file that doesn't read or parse is the bake's to report.
                let def = crate::resolve_source(assets_root, platform, &d.file)
                    .and_then(|p| std::fs::read_to_string(p).map_err(|e| e.to_string()))
                    .and_then(|t| crate::particles::ParticlesDef::from_ron(&t));
                if let Ok(def) = def {
                    needs.push((format!("particles/{name}"), def.sprite));
                }
            }
        }
        // A face draws these on the consoles, wherever its model is.
        for (_, path) in trino_scene::face::face_files(project) {
            if let Ok(def) = trino_scene::face::FaceDef::load(&path) {
                for sprite in def.sprites() {
                    needs.push((def.model_path(), sprite.to_string()));
                }
            }
        }
        // A language's table is in every package, and draws with these.
        if let Some(i18n) = &m.i18n {
            for (font, lang, atlas) in &i18n.resolved.atlases {
                if !gone(font) {
                    needs.push((format!("i18n/{lang}"), atlas.clone()));
                }
            }
            for (lang, fonts) in &i18n.overrides {
                for (font, to) in fonts {
                    for to in Platform::ALL.iter().filter_map(|p| to.get(*p)) {
                        if !gone(font) {
                            needs.push((format!("i18n/{lang}"), to));
                        }
                    }
                }
            }
        }
        // Every screen is in every package.
        for path in crate::ui::screen_files(project) {
            let Ok(def) = trino_scene::ui::ScreenDef::load(&path) else {
                continue;
            };
            let me = trino_scene::ui::blob_path(&def.name);
            needs.push((me.clone(), def.theme.font_path().to_string()));
            for (_, n) in def.nodes() {
                let shown = match &n.kind {
                    Kind::Image { sprite, .. } => sprite.as_str(),
                    Kind::Model3d { model, .. } => model.as_str(),
                    _ => "",
                };
                for what in [shown, &n.cvd_icon, &n.font] {
                    needs.push((me.clone(), what.to_string()));
                }
            }
        }
        if let Ok(Some(theme)) = trino_scene::access::load_theme(project) {
            let me = "ui/themes/high_contrast".to_string();
            needs.push((me, theme.font_path().to_string()));
        }
        if let Ok(Some(def)) = trino_scene::services::load(project) {
            for icon in def.achievements.into_iter().filter_map(|a| a.icon) {
                needs.push(("assets/achievements.ron".into(), icon));
            }
        }
        let mut lib = None;
        for (name, decl) in &m.scenes {
            let me = format!("scenes/{name}");
            if gone(&me) {
                continue;
            }
            let scene = trino_scene::Scene::load(&project.join(&decl.file))?;
            let lib = lib.get_or_insert_with(|| {
                let mut lib = trino_scene::Library::load(project);
                lib.impostors = crate::impostor::baked(assets_root);
                lib
            });
            for what in scene_needs(&scene, lib, &out.assets) {
                needs.push((me.clone(), what));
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

/// Which of the assets `gone` a baked scene draws, plays or names in its
/// `props`: models, levels of detail and impostors, sprites, glows and its
/// materials' textures, on any target.
fn scene_needs(
    scene: &trino_scene::Scene,
    lib: &trino_scene::Library,
    gone: &[String],
) -> Vec<String> {
    let mut out: Vec<String> = crate::groups::scene_assets(scene, lib)
        .into_iter()
        .map(|(path, _)| path)
        .collect();
    // A resolved draw keeps only the ids of these.
    let mut sprites = Vec::new();
    for target in trino_scene::Target::EVERY {
        for item in trino_scene::resolve_for(scene, lib, 0.0, target).items {
            let p = &item.params;
            sprites.extend(p.texture);
            sprites.extend(p.detail.map(|d| d.sprite));
            sprites.extend(item.glow.map(|g| g.sprite));
            for s in item.surface.iter().chain(item.sets.iter().flatten()) {
                sprites.extend(s.sprites());
            }
            for s in &item.surfaces {
                sprites.extend(s.texture);
                sprites.extend(s.detail.map(|d| d.sprite));
            }
            for l in &item.lod {
                if let trino_scene::LodDraw::Impostor(path, _) = &l.draw {
                    let name = path.strip_prefix("impostors/").unwrap_or(path);
                    out.push(crate::impostor::sprite_logical(name));
                    out.push(crate::impostor::blob_logical(name));
                }
            }
        }
    }
    out.extend(
        gone.iter()
            .filter(|g| sprites.contains(&trino_core::SpriteId::from_path(g)))
            .cloned(),
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project of [`TOML`] and more: files by path, from its root.
    fn project(more: &str, files: &[(&str, &str)]) -> (tempfile::TempDir, Manifest) {
        let dir = tempfile::tempdir().unwrap();
        for (path, text) in files {
            let p = dir.path().join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        }
        let m = toml::from_str(&format!("{TOML}{more}")).unwrap();
        (dir, m)
    }

    /// The package without `level2` is refused, naming both; the one with
    /// it is made.
    fn needs(more: &str, files: &[(&str, &str)], who: &str, what: &str) {
        let (dir, mut m) = project(more, files);
        let assets = dir.path().join("assets");
        let e = demo(&[]).apply(&mut m, &assets).unwrap_err();
        assert!(
            e.contains(&format!("`{who}`")) && e.contains(&format!("`{what}`")),
            "{e}"
        );
        let (_, mut m) = project(more, &[]);
        demo(&["level2"]).apply(&mut m, &assets).unwrap();
    }

    #[test]
    fn a_particle_needs_its_sprite() {
        needs(
            "[particles.dust]\nfile = \"dust.particles.ron\"\n",
            &[(
                "assets/shared/dust.particles.ron",
                &crate::particles::ParticlesDef::new("sprites/late").to_ron(),
            )],
            "particles/dust",
            "sprites/late",
        );
    }

    #[test]
    fn a_screen_needs_its_images_and_fonts() {
        let screen = |node: &str| {
            format!("(version: 1, name: \"title\", root: (kind: Stack(), children: [{node}]))")
        };
        needs(
            "",
            &[(
                "ui/title.ui.ron",
                &screen("(kind: Image(sprite: \"sprites/late\"))"),
            )],
            "ui/title",
            "sprites/late",
        );
        needs(
            "[fonts.big]\nfile = \"f.png\"\ncell = [6, 10]\ngroups = [\"level2\"]\n",
            &[(
                "ui/title.ui.ron",
                &screen("(kind: Text, text: \"x\", font: \"fonts/big\")"),
            )],
            "ui/title",
            "fonts/big",
        );
    }

    #[test]
    fn a_language_needs_its_own_atlas() {
        let (dir, mut m) = project(
            "[i18n]\ngroups = true\ndefault = \"en-US\"\n\
             [fonts.text]\nfile = \"f.ttf\"\nsize = 10\nchars = \"auto\"\nper_language = true\n",
            &[
                (
                    "assets/i18n/en-US.ron",
                    "(lang: \"en-US\", entries: {\"a\": \"A\"})",
                ),
                (
                    "assets/i18n/pt-BR.ron",
                    "(lang: \"pt-BR\", entries: {\"a\": \"\u{c1}\"})",
                ),
            ],
        );
        let assets = dir.path().join("assets");
        crate::i18n::resolve(&mut m, &assets).unwrap();
        let e = demo(&[]).apply(&mut m, &assets).unwrap_err();
        assert!(
            e.contains("`i18n/pt-BR`") && e.contains("`fonts/text@pt-BR`"),
            "{e}"
        );
        demo(&["i18n-pt-br"]).apply(&mut m, &assets).unwrap();
    }

    const SCENE: &str = "[scenes.hall]\nfile = \"scenes/hall.scene.ron\"\n";

    #[test]
    fn a_scene_needs_the_groups_it_loads() {
        needs_group("requires: [\"boot\", \"level2\"], entities: []");
    }

    fn needs_group(body: &str) {
        let text = format!("(version: 6, name: \"hall\", {body})");
        let (dir, mut m) = project(SCENE, &[("scenes/hall.scene.ron", &text)]);
        let assets = dir.path().join("assets");
        let e = demo(&["level1"]).apply(&mut m, &assets).unwrap_err();
        assert!(e.contains("`scenes/hall`") && e.contains("`level2`"), "{e}");
        demo(&["level2"]).apply(&mut m, &assets).unwrap();
    }

    #[test]
    fn a_scene_needs_what_it_draws() {
        needs(
            SCENE,
            &[(
                "scenes/hall.scene.ron",
                "(version: 6, name: \"hall\", entities: [\
                 (name: \"sign\", sprite: Some((path: \"sprites/late\")))])",
            )],
            "scenes/hall",
            "sprites/late",
        );
    }

    #[test]
    fn a_models_collision_and_graph_go_with_it() {
        let graph = "(model: \"models/boss\", params: {}, \
                     states: {\"idle\": Clip(clip: \"idle\")}, transitions: [])";
        let (dir, mut m) = project(
            "[models.boss]\nfile = \"b.glb\"\ncollision = \"visual\"\ngroups = [\"level2\"]\n\
             [models.hero]\nfile = \"h.glb\"\ncollision = \"visual\"\n",
            &[("assets/anim/boss.anim.ron", graph)],
        );
        let out = demo(&[]).apply(&mut m, &dir.path().join("assets")).unwrap();
        assert_eq!(out.derived, ["collision/boss", "anim/boss"]);
    }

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
