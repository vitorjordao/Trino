//! Particle effects as text: `assets/shared/particles/<name>.particles.ron`
//! (an [`ParticlesDef`]) declared as `[particles.<name>]` in the manifest,
//! baked per platform into a `TPFX` blob (`trino_core::particles::Effect`)
//! that games load with `Platform::blob(BlobId::from_path("particles/<name>"))`.
//!
//! Each platform can cap the live particles or turn the effect off; the
//! bake writes that platform's cap. The consoles' expanded tiers (the N64's
//! Expansion Pak, the New 3DS) have caps of their own (`n64_expanded`,
//! `n3ds_new`, following the console's when unset): their build bakes both
//! and the console loads the one its hardware has (ADR 0020). The editor's particle inspector edits
//! these files (live preview, burst, cost) and `cargo xtask particles`
//! checks and simulates them — the same functions.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

use trino_core::particles::{Effect, EffectPlayer, EffectSource, TPFX_BYTES};
use trino_core::{Color, Emitter, ParticleSystem, SpriteId, Vec2, Vec3};

use trino_scene::Target;

/// v3: a cap per console hardware tier (`n64_expanded`, `n3ds_new`, issue
/// #54). v2: a `web` cap (issue #47). v1 and v2 files load unchanged.
pub const DEF_VERSION: u32 = 3;
pub const DEF_EXT: &str = ".particles.ron";
/// The most particles an effect may keep alive (runtime systems are fixed
/// size; past this a console spends its frame on billboards).
pub const MAX_PARTICLES: u16 = 512;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ParticlesDef {
    pub version: u32,
    /// The particle sprite (`sprites/smoke`); a flipbook laid left to right.
    pub sprite: String,
    /// Particles per second while emitting.
    #[serde(default = "d_rate")]
    pub rate: f32,
    /// Lifetime range, seconds.
    #[serde(default = "d_life")]
    pub life: (f32, f32),
    /// Initial speed range along `direction`, within the cone.
    #[serde(default = "d_speed")]
    pub speed: (f32, f32),
    #[serde(default = "d_dir")]
    pub direction: [f32; 3],
    /// Cone half-angle around `direction`, **degrees**.
    #[serde(default = "d_spread")]
    pub spread: f32,
    #[serde(default)]
    pub gravity: [f32; 3],
    /// Size at birth and at death (world units).
    #[serde(default = "d_size")]
    pub size: (f32, f32),
    /// Color at birth and at death (alpha fades).
    #[serde(default = "d_color")]
    pub color: ([u8; 4], [u8; 4]),
    /// Flipbook frames (0 = the whole sprite) and their size in pixels.
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub frames: u16,
    #[serde(default, skip_serializing_if = "is_zero2")]
    pub frame_size: [f32; 2],
    /// The most particles alive at once (every platform, unless capped).
    #[serde(default = "d_max")]
    pub max: u16,
    #[serde(default, skip_serializing_if = "ParticlePlatforms::is_empty")]
    pub platforms: ParticlePlatforms,
}

fn is_zero_u16(v: &u16) -> bool {
    *v == 0
}
fn is_zero2(v: &[f32; 2]) -> bool {
    *v == [0.0, 0.0]
}
fn d_rate() -> f32 {
    10.0
}
fn d_life() -> (f32, f32) {
    (1.0, 1.0)
}
fn d_speed() -> (f32, f32) {
    (1.0, 1.0)
}
fn d_dir() -> [f32; 3] {
    [0.0, 1.0, 0.0]
}
fn d_spread() -> f32 {
    17.0
}
fn d_size() -> (f32, f32) {
    (0.5, 0.5)
}
fn d_color() -> ([u8; 4], [u8; 4]) {
    ([255; 4], [255; 4])
}
fn d_max() -> u16 {
    32
}

/// Per-platform caps (`None` = the effect's `max`; the Web takes the PC's
/// cap when it has none and a hardware tier its console's, like scene
/// variants).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct ParticlePlatforms {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pc: Option<PlatformCap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n64: Option<PlatformCap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n3ds: Option<PlatformCap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<PlatformCap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n64_expanded: Option<PlatformCap>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub n3ds_new: Option<PlatformCap>,
}

impl ParticlePlatforms {
    pub fn is_empty(&self) -> bool {
        Target::EVERY.iter().all(|t| self.own(*t).is_none())
    }

    /// The cap `t` uses: its own, else its fallback's (the PC's for the
    /// Web, the console's for a tier).
    pub fn get(&self, t: impl Into<Target>) -> Option<&PlatformCap> {
        let t = t.into();
        self.own(t)
            .or_else(|| t.fallback().and_then(|f| self.own(f)))
    }

    /// The cap written for `t` itself (no fallback).
    pub fn own(&self, t: impl Into<Target>) -> Option<&PlatformCap> {
        match t.into() {
            Target::Pc => self.pc.as_ref(),
            Target::N64 => self.n64.as_ref(),
            Target::N3ds => self.n3ds.as_ref(),
            Target::Web => self.web.as_ref(),
            Target::N64Expanded => self.n64_expanded.as_ref(),
            Target::N3dsNew => self.n3ds_new.as_ref(),
        }
    }

    pub fn get_mut(&mut self, t: impl Into<Target>) -> &mut Option<PlatformCap> {
        match t.into() {
            Target::Pc => &mut self.pc,
            Target::N64 => &mut self.n64,
            Target::N3ds => &mut self.n3ds,
            Target::Web => &mut self.web,
            Target::N64Expanded => &mut self.n64_expanded,
            Target::N3dsNew => &mut self.n3ds_new,
        }
    }
}

/// One platform's limit.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub struct PlatformCap {
    /// The most particles alive there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<u16>,
    /// The effect does not run there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub disabled: bool,
}

impl ParticlesDef {
    pub fn new(sprite: impl Into<String>) -> Self {
        ParticlesDef {
            version: DEF_VERSION,
            sprite: sprite.into(),
            rate: d_rate(),
            life: d_life(),
            speed: d_speed(),
            direction: d_dir(),
            spread: d_spread(),
            gravity: [0.0; 3],
            size: d_size(),
            color: d_color(),
            frames: 0,
            frame_size: [0.0; 2],
            max: d_max(),
            platforms: ParticlePlatforms::default(),
        }
    }

    pub fn from_ron(text: &str) -> Result<Self, String> {
        let mut d: ParticlesDef =
            ron::from_str(text).map_err(|e| format!("particles parse error: {e}"))?;
        if d.version > DEF_VERSION {
            return Err(format!(
                "particles version {} is newer than this engine understands ({DEF_VERSION})",
                d.version
            ));
        }
        // v1 is v2 without the Web, v2 is v3 without the tiers: they save
        // as v3.
        d.version = DEF_VERSION;
        d.validate()?;
        Ok(d)
    }

    pub fn to_ron(&self) -> String {
        let config = ron::ser::PrettyConfig::default().struct_names(false);
        ron::ser::to_string_pretty(self, config).expect("serialization cannot fail")
    }

    /// Values the runtime can play: ranges in order, positive lifetimes,
    /// a cone within 180°, caps within [`MAX_PARTICLES`].
    pub fn validate(&self) -> Result<(), String> {
        let range = |what: &str, (a, b): (f32, f32), min: f32| {
            if !(a.is_finite() && b.is_finite()) || a < min || b < a {
                Err(format!("{what} ({a}, {b}): need {min} <= min <= max"))
            } else {
                Ok(())
            }
        };
        range("life", self.life, 0.001)?;
        range("speed", self.speed, 0.0)?;
        if !(self.size.0 >= 0.0 && self.size.1 >= 0.0) {
            return Err("size must not be negative".into());
        }
        if !(self.rate >= 0.0 && self.rate.is_finite()) {
            return Err(format!("rate {}: must be >= 0", self.rate));
        }
        if !(0.0..=180.0).contains(&self.spread) {
            return Err(format!("spread {}°: 0..=180", self.spread));
        }
        let d = self.direction;
        if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] < 1e-8 {
            return Err("direction is zero".into());
        }
        let caps = [Some(self.max)]
            .into_iter()
            .chain(Target::EVERY.map(|t| self.platforms.own(t).and_then(|c| c.max)));
        for c in caps.flatten() {
            if c > MAX_PARTICLES {
                return Err(format!("max {c}: at most {MAX_PARTICLES}"));
            }
        }
        if self.frames > 0 && (self.frame_size[0] <= 0.0 || self.frame_size[1] <= 0.0) {
            return Err("a flipbook needs a frame_size".into());
        }
        Ok(())
    }

    /// The runtime emitter.
    pub fn emitter(&self) -> Emitter {
        let c = |c: [u8; 4]| Color::rgba(c[0], c[1], c[2], c[3]);
        Emitter {
            sprite: SpriteId::from_path(&self.sprite),
            rate: self.rate,
            life: self.life,
            speed: self.speed,
            direction: Vec3::new(self.direction[0], self.direction[1], self.direction[2]),
            spread: self.spread.to_radians(),
            gravity: Vec3::new(self.gravity[0], self.gravity[1], self.gravity[2]),
            size: self.size,
            color: (c(self.color.0), c(self.color.1)),
            frames: self.frames,
            frame_size: Vec2::new(self.frame_size[0], self.frame_size[1]),
        }
    }

    /// The most particles alive on `target` (a build platform or a
    /// hardware tier; 0 = off there).
    pub fn cap(&self, target: impl Into<Target>) -> u16 {
        match self.platforms.get(target) {
            Some(c) if c.disabled => 0,
            Some(c) => c.max.unwrap_or(self.max),
            None => self.max,
        }
    }

    /// The baked effect for `target`.
    pub fn effect(&self, target: impl Into<Target>) -> Effect {
        Effect {
            emitter: self.emitter(),
            max: self.cap(target),
        }
    }

    /// Its `TPFX` blob for `target`.
    pub fn tpfx(&self, target: impl Into<Target>) -> Vec<u8> {
        let mut out = [0u8; TPFX_BYTES];
        self.effect(target).write(&mut out);
        out.to_vec()
    }
}

/// Bake the effect file at `path` for `target` (a build platform or a
/// hardware tier).
pub fn bake(path: &std::path::Path, target: impl Into<Target>) -> Result<Vec<u8>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let def = ParticlesDef::from_ron(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(def.tpfx(target))
}

/// What an effect costs on a platform, over a deterministic run.
#[derive(Clone, Debug, PartialEq)]
pub struct SimReport {
    /// A build's platform or a hardware tier (`n64_expanded`, `n3ds_new`).
    pub platform: Target,
    pub cap: u16,
    /// Live particles at the end of the run and the most at once.
    pub live: usize,
    pub peak: usize,
    /// Triangles at the peak (2 per particle).
    pub peak_tris: usize,
    /// Estimated N64 time of the peak frame's billboards (µs).
    pub peak_n64_us: u32,
    /// FNV-1a of the final particles' positions (mm): the same on every
    /// target for the same seed.
    pub hash: u32,
}

/// Run the effect for `seconds` at 30 fps with `seed` on `target` (a
/// platform or a hardware tier).
pub fn simulate(
    def: &ParticlesDef,
    target: impl Into<Target>,
    seconds: f32,
    seed: u32,
) -> SimReport {
    let platform = target.into();
    let effect = def.effect(platform);
    let mut sys: Box<ParticleSystem<{ MAX_PARTICLES as usize }>> =
        Box::new(ParticleSystem::from_effect(&effect, seed));
    let mut peak = 0;
    let steps = (seconds * 30.0).round() as usize;
    for _ in 0..steps {
        sys.update(1.0 / 30.0);
        peak = peak.max(sys.len());
    }
    SimReport {
        platform,
        cap: effect.max,
        live: sys.len(),
        peak,
        peak_tris: peak * 2,
        peak_n64_us: trino_core::perf::N64_COST.billboards_us(peak as u32),
        hash: position_hash(sys.particles()),
    }
}

/// FNV-1a over particle positions rounded to millimeters.
pub fn position_hash(particles: &[trino_core::particles::Particle]) -> u32 {
    let mut h: u32 = 0x811c_9dc5;
    for p in particles {
        for v in [p.pos.x, p.pos.y, p.pos.z] {
            for b in ((v * 1000.0).round() as i32).to_le_bytes() {
                h ^= b as u32;
                h = h.wrapping_mul(0x0100_0193);
            }
        }
    }
    h
}

/// `assets/shared/particles/<name>.particles.ron`.
pub fn def_file(assets_root: &std::path::Path, name: &str) -> std::path::PathBuf {
    assets_root
        .join("shared/particles")
        .join(format!("{name}{DEF_EXT}"))
}

/// Write `def` as effect `name` and declare `[particles.<name>]` once.
/// Returns whether the manifest changed.
pub fn save(assets_root: &std::path::Path, name: &str, def: &ParticlesDef) -> Result<bool, String> {
    if !crate::manifest::edit::valid_name(name) {
        return Err(format!(
            "effect name `{name}`: lowercase letters, digits, - and _"
        ));
    }
    def.validate()?;
    let path = def_file(assets_root, name);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(&path, def.to_ron()).map_err(|e| format!("{}: {e}", path.display()))?;
    let mpath = assets_root.join("manifest.toml");
    let text = std::fs::read_to_string(&mpath).map_err(|e| format!("{}: {e}", mpath.display()))?;
    if crate::manifest::edit::has_table(&text, "particles", name) {
        return Ok(false);
    }
    let mut out = text.trim_end().to_string();
    out.push_str(&format!(
        "\n\n[particles.{name}]\nfile = \"particles/{name}{DEF_EXT}\"\n"
    ));
    std::fs::write(&mpath, out).map_err(|e| format!("{}: {e}", mpath.display()))?;
    Ok(true)
}

/// What [`load_all`] reads: the manifest, and every place where the file of an
/// effect it declares can be, there or not yet. When one of them changes, comes
/// or goes, the effects are to be read again.
pub fn files(assets: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = vec![assets.join("manifest.toml")];
    if let Ok(manifest) = crate::Manifest::load(&out[0]) {
        for decl in manifest.particles.values() {
            out.extend(["pc", "shared"].map(|dir| assets.join(dir).join(&decl.file)));
        }
    }
    out
}

/// Every `[particles.*]` effect of the project whose assets are in `assets`
/// that parses, by its name in the manifest.
pub fn load_all(assets: &std::path::Path) -> BTreeMap<String, ParticlesDef> {
    let Ok(manifest) = crate::Manifest::load(&assets.join("manifest.toml")) else {
        return Default::default();
    };
    let read = |file: &str| {
        let path = crate::resolve_source(assets, crate::Platform::Pc, file).ok()?;
        ParticlesDef::from_ron(&std::fs::read_to_string(path).ok()?).ok()
    };
    let all = manifest.particles.iter();
    all.filter_map(|(name, decl)| Some((name.clone(), read(&decl.file)?)))
        .collect()
}

/// An effect that plays this frame, for [`EffectPlayback::play`].
pub struct Playing {
    /// Whose it is: its name path and, of those with one name, which.
    pub key: (String, u32),
    pub effect: Effect,
    pub matrix: trino_core::Mat34,
}

/// Plays the particle effects of a scene's entities (`particles`, issue #339)
/// with no game code: the PC scene player and `cargo xtask scene shot`. One
/// system per entity, by its name path and, of siblings with one name, which.
#[derive(Default)]
pub struct EffectPlayback {
    playing: HashMap<(String, u32), Box<EffectPlayer<1, { MAX_PARTICLES as usize }>>>,
}

impl EffectPlayback {
    /// The most entities that play at once: past them the farthest from the
    /// eye wait. (One that plays nothing is not among them.)
    pub const MAX: usize = 64;

    /// Advance by `dt` the effects `items` carry, as `target` plays them
    /// (`scale`: the quality's, 1 on a console), seen from `eye`. What it
    /// says is what keeps an effect from playing.
    pub fn step<'a>(
        &mut self,
        defs: &BTreeMap<String, ParticlesDef>,
        items: impl IntoIterator<Item = &'a trino_scene::DrawItem>,
        target: impl Into<Target>,
        (eye, scale): (Vec3, f32),
        dt: f32,
    ) -> Vec<String> {
        let target = target.into();
        let mut said = Vec::new();
        let mut named: HashMap<&str, u32> = HashMap::new();
        let mut play = Vec::new();
        for item in items {
            let Some(p) = &item.particles else { continue };
            let nth = named.entry(&item.name).or_default();
            let key = (item.name.clone(), *nth);
            *nth += 1;
            // (With its folder, as a game asks for its blob.)
            let name = p.effect.strip_prefix("particles/");
            let Some(def) = name.and_then(|n| defs.get(n)) else {
                said.push(format!("{}: no effect `{}`", item.name, p.effect));
                continue;
            };
            let effect = def.effect(target);
            if p.playing {
                play.push(Playing {
                    key,
                    effect,
                    matrix: item.matrix,
                });
            }
        }
        self.play(play, (eye, scale), dt);
        said
    }

    /// [`step`](Self::step) for a scene that runs: advance by `dt` these
    /// effects, each where its entity is now. What one left out had in the
    /// air ends all the same.
    pub fn play(&mut self, mut all: Vec<Playing>, (eye, scale): (Vec3, f32), dt: f32) {
        all.retain(|p| p.effect.max > 0 && p.effect.emitter.rate > 0.0);
        let far = |p: &Playing| {
            let d = p.matrix.transform_point(Vec3::ZERO) - eye;
            d.dot(d)
        };
        all.sort_by(|a, b| far(a).total_cmp(&far(b)));
        all.truncate(Self::MAX);
        let mut offered = HashMap::new();
        for Playing {
            key,
            effect,
            matrix,
        } in &all
        {
            let source = EffectSource {
                // (Its own stream, the same whatever else plays.)
                id: trino_core::asset_id(&key.0).wrapping_add(key.1),
                effect,
                matrix: *matrix,
                playing: true,
            };
            if !self.playing.contains_key(key) {
                self.playing.insert(key.clone(), Box::default());
            }
            offered.insert(key, source);
        }
        self.playing.retain(|key, player| {
            player.update(dt, scale, offered.get(key).copied());
            !player.is_empty() || offered.contains_key(key)
        });
    }

    /// Draw every particle (after `set_camera`), in the same order each time.
    pub fn draw(&self, r: &mut dyn trino_core::Renderer) {
        let mut names: Vec<_> = self.playing.keys().collect();
        names.sort();
        for n in names {
            self.playing[n].draw(r);
        }
    }

    /// Particles alive.
    pub fn len(&self) -> usize {
        self.playing.values().map(|p| p.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Nothing plays and nothing is in the air: another step shows the same.
    /// (Between two births of a slow effect there may be no particle either.)
    pub fn is_idle(&self) -> bool {
        self.playing.is_empty()
    }

    /// Every particle gone: another scene, the preview switched off.
    pub fn clear(&mut self) {
        self.playing.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Platform;

    #[test]
    fn the_web_takes_the_pc_cap_unless_it_has_its_own() {
        let mut d = ParticlesDef::new("sprites/smoke");
        d.max = 40;
        d.platforms.pc = Some(PlatformCap {
            max: Some(30),
            disabled: false,
        });
        assert_eq!(d.platforms.get(Platform::Web).and_then(|c| c.max), Some(30));
        d.platforms.web = Some(PlatformCap {
            max: Some(64),
            disabled: false,
        });
        assert_eq!(d.platforms.get(Platform::Web).and_then(|c| c.max), Some(64));
        // v1 files load and save as v2, `web` included.
        let v1 = d.to_ron().replace("version: 2", "version: 1");
        let back = ParticlesDef::from_ron(&v1).unwrap();
        assert_eq!(back.version, DEF_VERSION);
        assert!(back.to_ron().contains("web:"), "{}", back.to_ron());
    }

    #[test]
    fn caps_per_platform() {
        let mut d = ParticlesDef::new("sprites/smoke");
        d.max = 40;
        d.platforms.n64 = Some(PlatformCap {
            max: Some(12),
            disabled: false,
        });
        d.platforms.n3ds = Some(PlatformCap {
            max: None,
            disabled: true,
        });
        assert_eq!(d.cap(Platform::Pc), 40);
        assert_eq!(d.cap(Platform::N64), 12);
        assert_eq!(d.cap(Platform::N3ds), 0);
        assert!((d.emitter().spread - 17f32.to_radians()).abs() < 1e-6);
    }

    const DT: f32 = 1.0 / 60.0;

    /// Sixty a second for half a second: thirty alive.
    fn jet() -> BTreeMap<String, ParticlesDef> {
        let mut d = ParticlesDef::new("sprites/smoke");
        (d.rate, d.life, d.max) = (60.0, (0.5, 0.5), 40);
        d.platforms.n64 = Some(PlatformCap {
            max: Some(8),
            disabled: false,
        });
        BTreeMap::from([("jet".into(), d)])
    }

    /// Entities at `(name, x)`, each with the jet.
    fn items(of: &[(&str, f32)]) -> Vec<trino_scene::DrawItem> {
        let mut scene = trino_scene::Scene::new("s");
        for (name, x) in of {
            let mut e = trino_scene::Entity::new(*name);
            e.transform.pos[0] = *x;
            e.particles = Some(trino_scene::ParticlesComponent::new("particles/jet"));
            scene.entities.push(e);
        }
        trino_scene::resolve(&scene, &trino_scene::Library::default(), 0.0).items
    }

    fn play(p: &mut EffectPlayback, items: &[trino_scene::DrawItem], on: Platform, steps: u32) {
        for _ in 0..steps {
            let said = p.step(&jet(), items, on, (Vec3::ZERO, 1.0), DT);
            assert_eq!(said, [""; 0]);
        }
    }

    #[test]
    fn a_scene_plays_the_effects_of_its_entities() {
        let mut p = EffectPlayback::default();
        // (Two of one name are two.)
        let mut two = items(&[("torch", 0.0), ("torch", 3.0)]);
        play(&mut p, &two, Platform::Pc, 60);
        let full = p.len();
        assert!((56..=62).contains(&full), "{full}");
        // One stops: what it threw lives on, and nothing new comes.
        two[1].particles.as_mut().unwrap().playing = false;
        play(&mut p, &two, Platform::Pc, 10);
        assert!((full / 2 + 1..full - 5).contains(&p.len()), "{}", p.len());
        play(&mut p, &two, Platform::Pc, 30);
        assert_eq!(p.playing.len(), 1);
        // Out of the scene, the same.
        play(&mut p, &two[1..], Platform::Pc, 10);
        assert!(!p.is_empty());
        play(&mut p, &two[1..], Platform::Pc, 30);
        assert!(p.playing.is_empty());
        // A console's own cap, and a quality's.
        play(&mut p, &two, Platform::N64, 30);
        assert_eq!(p.len(), 8);
        p.clear();
        assert!(p.is_empty());
        for _ in 0..30 {
            p.step(&jet(), &two, Platform::Pc, (Vec3::ZERO, 0.25), DT);
        }
        assert_eq!(p.len(), 10);
    }

    /// Idle: another step shows the same. Not between two births of a slow
    /// one, nor while what one that stopped had in the air ends.
    #[test]
    fn idle_is_when_nothing_plays_and_nothing_is_in_the_air() {
        let mut one = items(&[("a", 0.0)]);
        let mut p = EffectPlayback::default();
        assert!(p.is_idle());
        one[0].particles.as_mut().unwrap().playing = false;
        play(&mut p, &one, Platform::Pc, 30);
        assert!(p.is_idle(), "it waits");
        one[0].particles.as_mut().unwrap().playing = true;
        play(&mut p, &one, Platform::Pc, 1);
        p.playing.values_mut().for_each(|p| p.clear());
        assert!(p.is_empty() && !p.is_idle(), "it plays");
        play(&mut p, &one, Platform::Pc, 30);
        one[0].particles.as_mut().unwrap().playing = false;
        play(&mut p, &one, Platform::Pc, 1);
        assert!(!p.is_empty() && !p.is_idle(), "some are in the air");
        play(&mut p, &one, Platform::Pc, 600);
        assert!(p.is_idle(), "they ended");
    }

    #[test]
    fn an_effect_the_project_has_not_is_said() {
        let mut one = items(&[("a", 0.0), ("b", 0.0)]);
        one[1].particles.as_mut().unwrap().effect = "particles/gone".into();
        let mut p = EffectPlayback::default();
        let said = p.step(&jet(), &one, Platform::Pc, (Vec3::ZERO, 1.0), DT);
        assert_eq!(said, ["b: no effect `particles/gone`"]);
        assert_eq!(p.playing.len(), 1, "the other plays");
    }

    /// By its folder, as a game's own `blob("particles/jet")`: without it a
    /// game plays nothing, and the tools say so.
    #[test]
    fn an_effect_without_its_folder_does_not_play() {
        let mut one = items(&[("a", 0.0)]);
        one[0].particles.as_mut().unwrap().effect = "jet".into();
        let mut p = EffectPlayback::default();
        let said = p.step(&jet(), &one, Platform::Pc, (Vec3::ZERO, 1.0), DT);
        assert_eq!(said, ["a: no effect `jet`"]);
        assert!(p.playing.is_empty());
    }

    /// Those that play nothing take no place from those that do.
    #[test]
    fn what_plays_nothing_takes_no_place() {
        let mut defs = jet();
        let with = |f: fn(&mut ParticlesDef)| {
            let mut d = jet().remove("jet").unwrap();
            f(&mut d);
            d
        };
        let off = Some(PlatformCap {
            max: None,
            disabled: true,
        });
        defs.insert("off".into(), {
            let mut d = with(|_| ());
            d.platforms.pc = off;
            d
        });
        defs.insert("none".into(), with(|d| d.max = 0));
        defs.insert("still".into(), with(|d| d.rate = 0.0));
        let names: Vec<_> = (0..EffectPlayback::MAX + 1)
            .map(|i| format!("e{i}"))
            .collect();
        // The nearest of all is the last.
        let far = names.len() as f32;
        let of: Vec<_> = (names.iter().enumerate())
            .map(|(i, n)| (n.as_str(), far - i as f32))
            .collect();
        for quiet in ["paused", "off", "none", "still"] {
            let mut all = items(&of);
            for i in &mut all[1..] {
                let p = i.particles.as_mut().unwrap();
                match quiet {
                    "paused" => p.playing = false,
                    name => p.effect = format!("particles/{name}"),
                }
            }
            let mut p = EffectPlayback::default();
            for _ in 0..10 {
                let said = p.step(&defs, &all, Platform::Pc, (Vec3::ZERO, 1.0), DT);
                assert_eq!(said, [""; 0]);
            }
            assert!(p.playing.contains_key(&("e0".into(), 0)), "{quiet}");
            assert_eq!(p.playing.len(), 1, "{quiet}");
            assert!(p.len() > 5, "{quiet}");
        }
    }

    /// The manifest and each place where a declared effect's file can be.
    #[test]
    fn the_files_of_the_effects_are_wherever_the_manifest_says() {
        let tmp = tempfile::tempdir().unwrap();
        let assets = tmp.path();
        assert_eq!(files(assets), [assets.join("manifest.toml")]);
        let manifest = "version = 1\n\n[particles.a]\nfile = \"particles/a.particles.ron\"\n\n\
                        [particles.b]\nfile = \"b.particles.ron\"\n";
        std::fs::write(assets.join("manifest.toml"), manifest).unwrap();
        let own = [
            "manifest.toml",
            "pc/particles/a.particles.ron",
            "shared/particles/a.particles.ron",
            "pc/b.particles.ron",
            "shared/b.particles.ron",
        ];
        assert_eq!(files(assets), own.map(|f| assets.join(f)));
        // `load_all` finds each in one of them.
        for (file, rate) in [("shared/b.particles.ron", 3.0), ("pc/b.particles.ron", 4.0)] {
            let path = assets.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let mut d = ParticlesDef::new("sprites/smoke");
            d.rate = rate;
            std::fs::write(path, d.to_ron()).unwrap();
            let all = load_all(assets);
            assert_eq!((all.len(), all["b"].rate), (1, rate));
        }
    }

    #[test]
    fn past_the_most_the_nearest_play() {
        let far = EffectPlayback::MAX + 6;
        let names: Vec<_> = (0..far).map(|i| format!("e{i}")).collect();
        // The farthest first in the scene.
        let places = names.iter().enumerate();
        let of: Vec<_> = places
            .map(|(i, n)| (n.as_str(), (far - i) as f32))
            .collect();
        let mut p = EffectPlayback::default();
        play(&mut p, &items(&of), Platform::Pc, 1);
        assert_eq!(p.playing.len(), EffectPlayback::MAX);
        let has = |p: &EffectPlayback, n: usize| p.playing.contains_key(&(names[n].clone(), 0));
        assert!(!has(&p, 5) && has(&p, 6) && has(&p, far - 1));
        // The eye goes to the other end, and so do the places.
        let eye = Vec3::new(100.0, 0.0, 0.0);
        for _ in 0..40 {
            p.step(&jet(), &items(&of), Platform::Pc, (eye, 1.0), DT);
        }
        assert!(has(&p, 0) && !has(&p, far - 1));
    }
}
