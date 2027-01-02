//! The Inspector's texel density reading of the selected entity (issue #363,
//! ADR 0120): what its surfaces get on each platform the project targets, and
//! how that sits against `[art] texel_density`. Nothing without that key.
//!
//! The numbers are `trino_asset_pipeline::texel`'s, the ones `scene check`
//! and `scene budget` print. They are measured again only when the scene, an
//! asset or the manifest changes; a large scene's on a thread, once it stops
//! changing ([`crate::later`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use eframe::egui;
use trino_asset_pipeline::texel::{self, Periods, Surface, Textures};
use trino_asset_pipeline::{Manifest, Platform};
use trino_core::texel_density::Verdict;
use trino_scene::{Library, Scene, Target};

use crate::changes::Noted;
use crate::kept::Content;
use crate::later::Later;

/// A platform's line of the reading.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub platform: Platform,
    /// `PC 256 px/m, target 512: under (+1 more)`.
    pub text: String,
    pub verdict: Option<Verdict>,
    /// Every surface of the entity, and what would bring the shown one to
    /// its target.
    pub detail: String,
}

/// The baked models a reading measures.
pub struct Meshes {
    /// The consoles' own bakes, over the PC's.
    pub consoles: Arc<crate::app::ConsoleModels>,
    pub models: HashMap<u32, Arc<Vec<u8>>>,
}

impl Meshes {
    fn get(&self, target: Target, id: trino_core::ModelId) -> Option<&[u8]> {
        match self.consoles.get(&(target, id.0)) {
            Some(own) => own.as_deref(),
            None => self.models.get(&id.0).map(|m| m.as_slice()),
        }
    }
}

/// What the manifest says and each targeted platform's textures.
struct Art {
    assets: PathBuf,
    manifest: Manifest,
    textures: Vec<(Platform, Textures)>,
    /// The pictures decoded so far for this state of the assets.
    periods: Mutex<Periods>,
}

/// The asset state [`Art`] was read at: the bake's generation and the
/// manifest's time (an `[art]` edit rebakes nothing).
type Read = (u64, Option<SystemTime>);

/// Which entity of which document is read, over which assets.
type Of = (u64, Vec<usize>, Read);

#[derive(Default)]
pub struct TexelCache {
    art: Option<(Read, Option<Arc<Art>>)>,
    of: Option<Of>,
    /// Counts the entities and asset states read: what [`Later`] turns to.
    turn: u64,
    job: Later<Vec<Row>>,
    rows: Option<(Content, Vec<Row>)>,
}

/// What a reading is asked of.
pub struct Asked<'a> {
    pub assets: &'a Path,
    pub generation: u64,
    pub document: u64,
    pub content: Content,
    /// The selected entity.
    pub path: &'a [usize],
    /// The scene is small enough to be measured in the frame.
    pub small: bool,
    pub scene: &'a Scene,
    pub lib: &'a Noted<Library>,
}

impl TexelCache {
    /// The platforms the project holds to a density, with their textures.
    fn art(&mut self, assets: &Path, generation: u64) -> Read {
        let path = assets.join("manifest.toml");
        let time = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let read = (generation, time);
        if self.art.as_ref().is_none_or(|(at, _)| *at != read) {
            let art = Manifest::load(&path)
                .ok()
                .filter(Manifest::judges_texel_density)
                .map(|manifest| {
                    let textures = Platform::ALL
                        .into_iter()
                        .filter(|&p| {
                            let t = manifest.art.as_ref().and_then(|a| a.texel_density.as_ref());
                            t.and_then(|t| t.get(p)).is_some()
                        })
                        .map(|p| (p, Textures::load(assets, &manifest, p)))
                        .collect();
                    Arc::new(Art {
                        assets: assets.to_path_buf(),
                        manifest,
                        textures,
                        periods: Mutex::default(),
                    })
                });
            self.art = Some((read, art));
        }
        read
    }

    /// What the `density` view holds surfaces to on `platform`: the
    /// project's `[art]` target and tolerance, else the core's defaults.
    pub fn target(&mut self, assets: &Path, generation: u64, platform: Platform) -> (f32, f32) {
        self.art(assets, generation);
        let (default, tolerance) = trino_core::debug_view::DEFAULT_DENSITY;
        let art = (self.art.as_ref())
            .and_then(|(_, art)| art.as_ref())
            .and_then(|a| a.manifest.art.as_ref());
        let target = art.and_then(|a| a.texel_density.as_ref()?.get(platform));
        match target {
            Some(target) => (target, art.map_or(tolerance, |a| a.tolerance())),
            None => (default, tolerance),
        }
    }

    /// The reading of the entity asked about. A small scene's is made now; a
    /// large one's on a thread once the scene stops changing, the one before
    /// staying meanwhile. Empty without a target in the project or a textured
    /// surface on the entity. `meshes` is only asked when it is measured.
    pub fn reading(
        &mut self,
        ctx: &egui::Context,
        asked: Asked,
        meshes: impl FnOnce() -> Meshes,
    ) -> Vec<Row> {
        let read = self.art(asked.assets, asked.generation);
        let Some((_, Some(art))) = &self.art else {
            return Vec::new();
        };
        let art = art.clone();
        let of = (asked.document, asked.path.to_vec(), read);
        if self.of.as_ref() != Some(&of) {
            self.of = Some(of);
            self.turn += 1;
            self.rows = None;
        }
        self.job.turn_to(self.turn);
        let have = self.rows.as_ref().map(|r| r.0);
        if asked.small {
            if have != Some(asked.content) {
                let rows = rows(&art, asked.scene, asked.lib, asked.path, &meshes());
                self.rows = Some((asked.content, rows));
            }
        } else {
            let made = self.job.frame(ctx, asked.content, have, || {
                let (scene, lib) = (asked.scene.clone(), asked.lib.shared());
                let (path, meshes) = (asked.path.to_vec(), meshes());
                move || rows(&art, &scene, &lib, &path, &meshes)
            });
            if made.is_some() {
                self.rows = made;
            }
        }
        self.rows.as_ref().map(|r| r.1.clone()).unwrap_or_default()
    }

    /// Pictures decoded for the assets as they are.
    #[cfg(test)]
    pub fn decodes(&self) -> usize {
        let art = self.art.as_ref().and_then(|a| a.1.as_ref());
        art.map_or(0, |a| a.periods.lock().map_or(0, |p| p.decodes))
    }
}

/// A row per targeted platform for the entity at `path`.
fn rows(art: &Art, scene: &Scene, lib: &Library, path: &[usize], meshes: &Meshes) -> Vec<Row> {
    art.textures
        .iter()
        .filter_map(|(platform, textures)| {
            let target = Target::from(*platform);
            let s = texel::entity_surfaces(
                scene,
                lib,
                &art.manifest,
                target,
                textures,
                &|id| meshes.get(target, id),
                path,
            );
            row(*platform, &s, &|t| {
                art.periods.lock().map_or((1, 1), |mut p| {
                    p.get(&art.assets, &art.manifest, t, *platform)
                })
            })
        })
        .collect()
}

pub fn label(platform: Platform) -> &'static str {
    match platform {
        Platform::Pc => "PC",
        Platform::N64 => "N64",
        Platform::N3ds => "3DS",
        Platform::Web => "Web",
    }
}

/// How far a surface is from its target, as a ratio of 1 or more.
fn off_by(s: &Surface) -> f32 {
    let (Some(target), px) = (s.target, s.spread.median) else {
        return 0.0;
    };
    if px <= 0.0 {
        return f32::MAX;
    }
    (px / target).max(target / px)
}

/// The row of one platform: its surface furthest from the target.
fn row(
    platform: Platform,
    surfaces: &texel::SceneSurfaces,
    periods: &dyn Fn(&str) -> (u32, u32),
) -> Option<Row> {
    let judged = surfaces.surfaces.iter().filter(|s| s.verdict.is_some());
    let worst = judged.max_by(|a, b| off_by(a).total_cmp(&off_by(b)))?;
    let (target, verdict) = (worst.target?, worst.verdict?);
    let off = surfaces.off_target().len();
    let more = if off > 1 {
        format!(" (+{} more)", off - 1)
    } else {
        String::new()
    };
    let text = format!(
        "{} {:.0} px/m, target {target:.0}: {}{more}",
        label(platform),
        worst.spread.median,
        verdict.label()
    );
    let mut detail: Vec<String> = surfaces
        .surfaces
        .iter()
        .map(|s| {
            format!(
                "{} submesh {} {} {} {}x{}: {:.0} px/m ({:.0} to {:.0}), stretch {:.2}",
                s.entity,
                s.submesh,
                s.use_.label(),
                s.texture,
                s.size.0,
                s.size.1,
                s.spread.median,
                s.spread.p5,
                s.spread.p95,
                s.spread.stretch,
            )
        })
        .collect();
    if verdict != Verdict::Ok {
        // (The picture is read only for a surface above its target.)
        let repeats = match verdict {
            Verdict::Over => periods(&worst.texture),
            _ => (1, 1),
        };
        detail.push(worst.advice(repeats, surfaces.tolerance, surfaces.max_texture));
    }
    Some(Row {
        platform,
        text,
        verdict: Some(verdict),
        detail: detail.join("\n"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A project whose 1 m box carries a 512² picture: above an N64 target.
    fn project(dir: &Path) {
        std::fs::create_dir_all(dir.join("shared/models")).unwrap();
        std::fs::write(
            dir.join("shared/models/cube.prim.ron"),
            "(shape: Box(size: (1.0, 1.0, 1.0)))",
        )
        .unwrap();
        let file = std::fs::File::create(dir.join("shared/big.png")).unwrap();
        let mut png = png::Encoder::new(file, 512, 512);
        png.set_color(png::ColorType::Rgba);
        png.write_header()
            .unwrap()
            .write_image_data(&vec![200; 512 * 512 * 4])
            .unwrap();
        std::fs::write(
            dir.join("manifest.toml"),
            "version = 1\n[art]\ntexel_density = { n64 = 32 }\n\
             [sprites.big]\nfile = \"big.png\"\n\
             [models.cube]\nfile = \"models/cube.prim.ron\"\ntexture = \"sprites/big\"\n",
        )
        .unwrap();
    }

    /// `n` boxes in a row.
    fn scene(n: usize) -> Scene {
        let mut scene = Scene::new("s");
        scene.entities = (0..n)
            .map(|i| {
                trino_scene::Entity::new(format!("box-{i}"))
                    .at([i as f32 * 2.0, 0.0, 0.0])
                    .with_model(trino_scene::ModelComponent::new("models/cube"))
            })
            .collect();
        scene
    }

    #[test]
    fn the_density_view_takes_the_projects_target_for_the_look() {
        let tmp = tempfile::tempdir().unwrap();
        project(tmp.path());
        let mut cache = TexelCache::default();
        let of = |cache: &mut TexelCache, p| cache.target(tmp.path(), 1, p);
        assert_eq!(of(&mut cache, Platform::N64), (32.0, 0.25));
        // A platform the project names no target for, and a project with no
        // `[art]` at all, take the core's.
        let default = trino_core::debug_view::DEFAULT_DENSITY;
        assert_eq!(of(&mut cache, Platform::Pc), default);
        std::fs::write(tmp.path().join("manifest.toml"), "version = 1\n").unwrap();
        assert_eq!(cache.target(tmp.path(), 2, Platform::N64), default);
    }

    #[test]
    fn a_large_scene_is_read_off_the_frame_and_a_picture_decoded_once() {
        let tmp = tempfile::tempdir().unwrap();
        project(tmp.path());
        let manifest = Manifest::load(&tmp.path().join("manifest.toml")).unwrap();
        let id = trino_core::ModelId(trino_core::asset_id("models/cube"));
        let source = tmp.path().join("shared/models/cube.prim.ron");
        let options = manifest.models["cube"].options_for(Platform::N64, "cube");
        let blob = trino_asset_pipeline::bake_model(&source, &options).unwrap();
        let meshes = || Meshes {
            consoles: Default::default(),
            models: HashMap::from([(id.0, Arc::new(blob.clone()))]),
        };
        let ctx = egui::Context::default();
        let lib = Noted::new(Library::default());
        let mut cache = TexelCache::default();
        let large = scene(crate::later::IN_FRAME + 1);
        let read = |cache: &mut TexelCache, scene: &Scene, rev: u64, small: bool| {
            let asked = Asked {
                assets: tmp.path(),
                generation: 1,
                document: 1,
                content: (rev, 0, 0),
                path: &[0],
                small,
                scene,
                lib: &lib,
            };
            cache.reading(&ctx, asked, meshes)
        };
        // A drag: the content changes each frame, and nothing is measured on
        // this thread.
        for rev in 1..10 {
            assert!(read(&mut cache, &large, rev, false).is_empty());
        }
        assert_eq!(cache.decodes(), 0);
        // It stops: the rows come from the thread.
        let mut rows = Vec::new();
        for _ in 0..2_000 {
            rows = read(&mut cache, &large, 9, false);
            if !rows.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(rows[0].text.starts_with("N64 512 px/m, target 32: over"));
        // Small scenes are read in the frame, the picture decoded once.
        let small = scene(2);
        for rev in 10..20 {
            assert_eq!(read(&mut cache, &small, rev, true).len(), 1);
        }
        assert_eq!(cache.decodes(), 1);
    }
}
