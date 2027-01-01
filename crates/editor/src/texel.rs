//! The Inspector's texel density reading of the selected entity (issue #363,
//! ADR 0120): what its surfaces get on each platform the project targets, and
//! how that sits against `[art] texel_density`. Nothing without that key.
//!
//! The numbers are `trino_asset_pipeline::texel`'s, the ones `scene check`
//! and `scene budget` print. They are measured again only when the scene, an
//! asset or the manifest changes.

use std::path::Path;
use std::time::SystemTime;

use trino_asset_pipeline::texel::{self, Surface, Textures};
use trino_asset_pipeline::{Manifest, Platform};
use trino_core::texel_density::Verdict;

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

/// What the manifest says and each targeted platform's textures.
struct Art {
    manifest: Manifest,
    textures: Vec<(Platform, Textures)>,
}

/// The asset state [`Art`] was read at: the bake's generation and the
/// manifest's time (an `[art]` edit rebakes nothing).
type Read = (u64, Option<SystemTime>);

#[derive(Default)]
pub struct TexelCache {
    art: Option<(Read, Option<Art>)>,
    reading: Option<((Read, crate::kept::Content, String), Vec<Row>)>,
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
                    Art { manifest, textures }
                });
            self.art = Some((read, art));
            self.reading = None;
        }
        read
    }

    /// The reading of the draw named `name`, measured again when the scene or
    /// an asset changed (`settled`: not in the middle of a drag, in which a
    /// large scene keeps the last one). Empty without a target in the project
    /// or a textured surface on the entity.
    pub fn reading<'m>(
        &mut self,
        assets: &Path,
        (generation, content): (u64, crate::kept::Content),
        name: &str,
        settled: bool,
        scene: (&trino_scene::Scene, &trino_scene::Library),
        meshes: &dyn Fn(Platform, trino_core::ModelId) -> Option<&'m [u8]>,
    ) -> Vec<Row> {
        let read = self.art(assets, generation);
        let Some((_, Some(art))) = &self.art else {
            return Vec::new();
        };
        let key = (read, content, name.to_string());
        match &self.reading {
            Some((at, rows)) if *at == key => return rows.clone(),
            Some((at, rows)) if !settled && at.2 == key.2 => return rows.clone(),
            _ => {}
        }
        let (scene, lib) = scene;
        let rows: Vec<Row> = art
            .textures
            .iter()
            .filter_map(|(platform, textures)| {
                let s = texel::entity_surfaces(
                    scene,
                    lib,
                    &art.manifest,
                    *platform,
                    textures,
                    &|id| meshes(*platform, id),
                    name,
                );
                row(*platform, &s, &|t| {
                    texel::periods_of(assets, &art.manifest, t, *platform)
                })
            })
            .collect();
        self.reading = Some((key, rows.clone()));
        rows
    }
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
                "submesh {} {} {} {}x{}: {:.0} px/m ({:.0} to {:.0}), stretch {:.2}",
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
        detail.push(worst.advice(periods(&worst.texture), surfaces.tolerance));
    }
    Some(Row {
        platform,
        text,
        verdict: Some(verdict),
        detail: detail.join("\n"),
    })
}
