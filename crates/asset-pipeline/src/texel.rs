//! Texel density of a project (issue #363, ADR 0120): the `[art]` targets of
//! `assets/manifest.toml`, what each textured surface of a model or a scene
//! gets in pixels per meter on each platform, and what falls outside the
//! target, worst first by its area on screen from the scene's cameras.
//!
//! The per-triangle number is [`trino_core::texel_density::triangle`]; this
//! module walks meshes and scenes with it. Nothing here bakes or changes a
//! byte: a project without `[art] texel_density` gets no judgement at all.
//!
//! What is measured:
//!
//! - every submesh's base texture (the material's over the baked one), which
//!   is also what a trim or an atlas on its own submesh is;
//! - the detail texture, at its `2^n` repeats per base repeat (reported, not
//!   judged: it is meant to be denser);
//! - each `SurfaceLayers` layer at its repeats per base repeat (judged): a
//!   scene's are those its materials name (`layers`, ADR 0047), the whole
//!   model's or a submesh's own, on the platforms that draw them (PC and
//!   Web). A layer's control picture and a material's maps are data, not
//!   surfaces;
//! - on the PC and the Web, each surface of a palette model (`SURF`, ADR
//!   0123) in the place of all of the above: its color texture over the
//!   triangles that name it, on the model's UVs times its `uv_scale`, or on
//!   the world's plane nearest the triangle at `span_m / uv_scale` meters a
//!   repeat. A triangle of several surfaces counts a third of its area for
//!   each corner. An instance's paint (`paint:`) is not read.
//!
//! The bind pose of a skinned model, its full mesh (no LOD level), and the
//! UVs' own tiling; scrolling moves a texture and doesn't change its size.
//! Impostors and 2D sprites are not surfaces and are left out.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use trino_core::math::{Vec2, Vec3};
use trino_core::math3d::Mat34;
use trino_core::palette::{MAX_ENTRIES, nearest_plane};
use trino_core::render3d::{Camera3, Mesh};
use trino_core::texel_density::{self, Verdict};
use trino_core::{ModelId, ModelParams, SpriteId, SubmeshSurface, SurfaceLayers};
use trino_scene::{Library, Scene, Target, resolve_for};

use crate::manifest::{Manifest, PerPlatform};
use crate::{Platform, resolve_source};

/// The tolerance of `[art]` without one: a quarter over or under.
pub const DEFAULT_TOLERANCE: f32 = 0.25;

/// `[art]` of the manifest: what the project's art is held to. Every key is
/// optional, and what is absent is not checked.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtDecl {
    /// Pixels per meter, one number or `{ pc = 512, web = 256, n3ds = 64,
    /// n64 = 32 }`. The Web without its own takes the PC's.
    #[serde(default)]
    pub texel_density: Option<PerPlatform<f32>>,
    /// The asset groups whose models `texel_density` holds. Empty: every
    /// model. Another model is judged only by its own `texel_density`.
    #[serde(default)]
    pub groups: Vec<String>,
    /// How far over or under is still on target (0.25 without it).
    #[serde(default)]
    pub tolerance: Option<f32>,
    /// The longest side a texture may have, per platform.
    #[serde(default)]
    pub max_texture: Option<PerPlatform<u32>>,
    /// MiB of textures a scene or an asset group may hold, per platform.
    #[serde(default)]
    pub texture_budget_mb: Option<PerPlatform<f32>>,
}

impl ArtDecl {
    pub fn tolerance(&self) -> f32 {
        self.tolerance.unwrap_or(DEFAULT_TOLERANCE)
    }

    /// The texture budget of `platform` in bytes.
    pub fn budget_bytes(&self, platform: Platform) -> Option<u64> {
        let mb = self.texture_budget_mb.as_ref()?.get(platform)?;
        Some((mb as f64 * 1024.0 * 1024.0) as u64)
    }

    pub fn max_texture(&self, platform: Platform) -> Option<u32> {
        self.max_texture.as_ref()?.get(platform)
    }

    /// Wrong keys and values, named.
    pub(crate) fn check(&self) -> Result<(), String> {
        let unknown = [
            (
                "texel_density",
                self.texel_density
                    .as_ref()
                    .map(PerPlatform::unknown_keys)
                    .unwrap_or_default(),
            ),
            (
                "max_texture",
                self.max_texture
                    .as_ref()
                    .map(PerPlatform::unknown_keys)
                    .unwrap_or_default(),
            ),
            (
                "texture_budget_mb",
                self.texture_budget_mb
                    .as_ref()
                    .map(PerPlatform::unknown_keys)
                    .unwrap_or_default(),
            ),
        ];
        for (key, names) in unknown {
            if let Some(k) = names.first() {
                return Err(format!(
                    "[art] {key}: unknown platform `{k}` (pc, n64, n3ds, web)"
                ));
            }
        }
        for p in Platform::ALL {
            if let Some(v) = self.texel_density.as_ref().and_then(|v| v.get(p))
                && !(v.is_finite() && v > 0.0)
            {
                return Err(format!(
                    "[art] texel_density {}: {v} (pixels per meter, more than 0)",
                    p.key()
                ));
            }
            if self.max_texture(p) == Some(0) {
                return Err(format!("[art] max_texture {}: 0 (texels)", p.key()));
            }
            if let Some(v) = self.texture_budget_mb.as_ref().and_then(|v| v.get(p))
                && !(v.is_finite() && v > 0.0)
            {
                return Err(format!(
                    "[art] texture_budget_mb {}: {v} (MiB, more than 0)",
                    p.key()
                ));
            }
        }
        let t = self.tolerance();
        if !(t.is_finite() && (0.0..1.0).contains(&t)) {
            return Err(format!("[art] tolerance: {t} (0 up to, not including, 1)"));
        }
        Ok(())
    }
}

/// A model's own `texel_density` (`[models.x]`): a thing held in the hand is
/// denser than the project, a far backdrop thinner. A number or a table by
/// platform; a platform it does not name takes the project's.
///
/// `Debug` always prints the same, so the bake record (`crate::record`) does
/// not rebake a model when only its target changes.
#[derive(Clone, Default, PartialEq, Deserialize)]
#[serde(transparent)]
pub struct TexelOverride(pub Option<PerPlatform<f32>>);

impl std::fmt::Debug for TexelOverride {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TexelOverride")
    }
}

impl TexelOverride {
    pub(crate) fn check(&self, model: &str) -> Result<(), String> {
        let Some(v) = &self.0 else {
            return Ok(());
        };
        if let Some(k) = v.unknown_keys().first() {
            return Err(format!(
                "models/{model}: texel_density: unknown platform `{k}` (pc, n64, n3ds, web)"
            ));
        }
        for p in Platform::ALL {
            if let Some(d) = v.get(p)
                && !(d.is_finite() && d > 0.0)
            {
                return Err(format!(
                    "models/{model}: texel_density {}: {d} (pixels per meter, more than 0)",
                    p.key()
                ));
            }
        }
        Ok(())
    }
}

impl Manifest {
    /// The px/m `model` (`models/<name>`) is held to on `platform`, `None`
    /// when the project declares no `[art] texel_density` or none for it.
    pub fn texel_target(&self, model: &str, platform: Platform) -> Option<f32> {
        let project = self.art.as_ref()?.texel_density.as_ref()?;
        let decl = model
            .strip_prefix("models/")
            .and_then(|m| self.models.get(m));
        let own = decl
            .and_then(|d| d.texel_density.0.as_ref())
            .and_then(|v| v.get(platform));
        let groups = &self.art.as_ref()?.groups;
        // (`groups_of`: a model that names no group is in `boot`.)
        let held = groups.is_empty()
            || decl.is_some() && self.groups_of(model).iter().any(|g| groups.contains(g));
        own.or_else(|| project.get(platform).filter(|_| held))
    }

    /// Whether the project declares `[art] texel_density`: without it no
    /// tool says anything about density.
    pub fn judges_texel_density(&self) -> bool {
        self.art.as_ref().is_some_and(|a| a.texel_density.is_some())
    }

    pub(crate) fn check_art(&self) -> Result<(), String> {
        if let Some(a) = &self.art {
            a.check()?;
            // A group no model is in holds nothing: a typo would read as
            // "every surface is on target".
            let held: Vec<String> = (self.models.keys())
                .flat_map(|m| self.groups_of(&format!("models/{m}")))
                .collect();
            if let Some(g) = a.groups.iter().find(|g| !held.contains(g)) {
                return Err(format!("[art] groups: no model is in `{g}`"));
            }
        }
        for (name, decl) in &self.models {
            decl.texel_density.check(name)?;
        }
        Ok(())
    }
}

/// What a surface uses a texture as.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Use {
    Base,
    Detail,
    /// `SurfaceLayers::layers[n]`.
    Layer(u8),
    /// The palette surface of index `n`.
    Entry(u8),
}

impl Use {
    pub fn label(self) -> String {
        match self {
            Use::Base => "base".into(),
            Use::Detail => "detail".into(),
            Use::Layer(n) => format!("layer {}", n + 1),
            Use::Entry(n) => format!("surface {n}"),
        }
    }

    /// Held to the target: a detail texture is denser on purpose.
    pub fn judged(self) -> bool {
        self != Use::Detail
    }
}

/// One texture on one submesh of a draw.
#[derive(Clone, Copy)]
pub struct Drawn<'a> {
    /// 0-based; 0 for a model without submeshes.
    pub submesh: usize,
    pub use_: Use,
    pub texture: SpriteId,
    /// Repeats per base repeat.
    pub uv_scale: f32,
    /// The submesh alone.
    pub mesh: Mesh<'a>,
    pub double_sided: bool,
    /// A palette's surface: only the triangles that name it are this one.
    pub entry: Option<EntryRead>,
}

/// How a palette surface is read on its mesh.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntryRead {
    /// What the vertices name it by.
    pub index: u8,
    /// Read on the world's plane nearest the triangle, and not by the
    /// model's UVs: the palette's `span_m`, meters a repeat before
    /// [`Drawn::uv_scale`].
    pub projected_m: Option<f32>,
}

/// The submeshes of one draw as a backend splits it: each with its index, its
/// part of the mesh and what it is drawn with.
fn parts<'a>(
    mesh: Mesh<'a>,
    params: &ModelParams,
    materials: &[SubmeshSurface],
) -> (bool, Vec<(usize, Mesh<'a>, ModelParams)>) {
    let split = params.submesh == 0 && mesh.submesh_count() > 0;
    let count = match (split, materials.is_empty()) {
        (false, _) => 1,
        (true, true) => mesh.submesh_count(),
        (true, false) => materials.len().min(mesh.submesh_count()),
    };
    let parts = (0..count).map(|i| {
        if split {
            let base = materials.get(i).map_or(*params, |s| s.over(params));
            (i, mesh.with_submesh(i as u8 + 1), base)
        } else {
            let i = (params.submesh as usize).saturating_sub(1);
            (i, mesh.with_submesh(params.submesh), *params)
        }
    });
    (split, parts.collect())
}

/// The textured surfaces of one draw of `mesh`, as a backend splits it:
/// `params` with `materials` (one per submesh, empty for one material over
/// the model), `layers` over the whole model and `sets`, the maps and layers
/// of each submesh that has its own (`DrawItem::sets`). A submesh without a
/// texture has none. A palette model's surfaces are [`Textures::drawn`]'s.
pub fn drawn<'a>(
    mesh: Mesh<'a>,
    params: &ModelParams,
    materials: &[SubmeshSurface],
    layers: Option<&SurfaceLayers>,
    sets: &[Option<trino_core::Surface>],
) -> Vec<Drawn<'a>> {
    let (split, parts) = parts(mesh, params, materials);
    let mut out = Vec::new();
    for (submesh, part, p) in parts {
        let Some(texture) = part.texture_for(&p) else {
            continue;
        };
        let mut add = |use_, texture, uv_scale| {
            out.push(Drawn {
                submesh,
                use_,
                texture,
                uv_scale,
                mesh: part,
                double_sided: p.double_sided,
                entry: None,
            })
        };
        add(Use::Base, texture, 1.0);
        if let Some(d) = p.detail {
            add(Use::Detail, d.sprite, (1u32 << d.scale_log2.min(15)) as f32);
        }
        // A submesh's own set takes the place of the model's.
        let own = match sets.get(submesh) {
            Some(Some(set)) if split => set.layers,
            _ => layers.copied(),
        };
        for (n, layer) in own
            .iter()
            .flat_map(|l| l.layers.iter().enumerate())
            .filter_map(|(n, l)| l.map(|l| (n, l)))
        {
            add(Use::Layer(n as u8), layer.sprite, layer.scale());
        }
    }
    out
}

/// What a reading needs of a palette: where each surface's color is and how it
/// lies on a mesh.
struct PaletteSurfaces {
    /// `surfaces/<name>`.
    logical: String,
    span_m: f32,
    /// By index: the color texture, `uv_scale` and `project`.
    entries: [Option<(SpriteId, f32, bool)>; MAX_ENTRIES],
}

impl PaletteSurfaces {
    /// The surfaces each part of `mesh` names.
    fn drawn<'a>(
        &self,
        mesh: Mesh<'a>,
        params: &ModelParams,
        materials: &[SubmeshSurface],
    ) -> Vec<Drawn<'a>> {
        let mut out = Vec::new();
        for (submesh, part, p) in parts(mesh, params, materials).1 {
            let mut named = [false; MAX_ENTRIES];
            for t in 0..part.index_count {
                named[surface_at(&part, part.index(t) as usize) as usize] = true;
            }
            for (index, entry) in self.entries.iter().enumerate() {
                let Some((texture, uv_scale, project)) = entry.filter(|_| named[index]) else {
                    continue;
                };
                out.push(Drawn {
                    submesh,
                    use_: Use::Entry(index as u8),
                    texture,
                    uv_scale,
                    mesh: part,
                    double_sided: p.double_sided,
                    entry: Some(EntryRead {
                        index: index as u8,
                        projected_m: project.then_some(self.span_m),
                    }),
                });
            }
        }
        out
    }
}

/// The palette surface vertex `i` names (the renderer's rule).
fn surface_at(mesh: &Mesh, i: usize) -> u8 {
    mesh.surf(i).map_or(0, |s| s[0] & 15)
}

/// Triangle `t` of `d`: its corners in the world, its texture coordinates and
/// the share of its area that is `d`'s (1, or the corners that name a
/// palette's surface over 3). `None` when none of it is.
fn triangle_of(d: &Drawn, matrix: &Mat34, t: usize) -> Option<([Vec3; 3], [Vec2; 3], f32)> {
    let at = [0, 1, 2].map(|k| d.mesh.index(t * 3 + k) as usize);
    let share = match d.entry {
        None => 1.0,
        Some(e) => {
            let named = at.iter().filter(|&&i| surface_at(&d.mesh, i) == e.index);
            match named.count() {
                0 => return None,
                n => n as f32 / 3.0,
            }
        }
    };
    let world = at.map(|i| matrix.transform_point(d.mesh.position(i)));
    let uv = match d.entry.and_then(|e| e.projected_m) {
        // (The renderer picks the plane by the pixel's smooth normal: they
        // differ only where a surface stands near 45 degrees.)
        Some(span) => {
            let n = (world[1] - world[0]).cross(world[2] - world[0]);
            world.map(|p| {
                let [u, v] = nearest_plane([p.x, p.y, p.z], [n.x, n.y, n.z]);
                Vec2::new(u / span, v / span)
            })
        }
        None => at.map(|i| d.mesh.uv(i)),
    };
    let uv = uv.map(|uv| Vec2::new(uv.x * d.uv_scale, uv.y * d.uv_scale));
    Some((world, uv, share))
}

/// A surface's density over its area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spread {
    /// Area-weighted median of the triangles' px/m, and the 5th and 95th
    /// percentiles.
    pub median: f32,
    pub p5: f32,
    pub p95: f32,
    /// Area-weighted median of the stretch between U and V (1 = none; 0 when
    /// every triangle's UVs are collapsed).
    pub stretch: f32,
    /// Surface, m².
    pub area: f32,
}

/// The value at the share `q` of the total weight, of `(value, weight)`
/// sorted by value.
fn percentile(sorted: &[(f32, f32)], total: f64, q: f64) -> f32 {
    let mut seen = 0.0f64;
    for &(v, w) in sorted {
        seen += w as f64;
        if seen >= total * q {
            return v;
        }
    }
    sorted.last().map_or(0.0, |&(v, _)| v)
}

/// [`Spread`] of `d` placed by `matrix`, its texture `size` texels. `None`
/// when no triangle has an area.
pub fn spread(d: &Drawn, matrix: &Mat34, size: (u32, u32)) -> Option<Spread> {
    let mut density = Vec::new();
    let mut stretch = Vec::new();
    for t in 0..d.mesh.index_count / 3 {
        let Some((world, uv, share)) = triangle_of(d, matrix, t) else {
            continue;
        };
        let Some(m) = texel_density::triangle(world, uv, size) else {
            continue;
        };
        density.push((m.px_per_m, m.area * share));
        if m.stretch() > 0.0 {
            stretch.push((m.stretch(), m.area * share));
        }
    }
    if density.is_empty() {
        return None;
    }
    let total = |v: &[(f32, f32)]| v.iter().map(|&(_, w)| w as f64).sum::<f64>();
    let by_value = |a: &(f32, f32), b: &(f32, f32)| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1));
    density.sort_by(by_value);
    stretch.sort_by(by_value);
    let (area, stretched) = (total(&density), total(&stretch));
    Some(Spread {
        median: percentile(&density, area, 0.5),
        p5: percentile(&density, area, 0.05),
        p95: percentile(&density, area, 0.95),
        stretch: percentile(&stretch, stretched, 0.5),
        area: area as f32,
    })
}

// ---------------------------------------------------------------------------
// Models (`model inspect`).

/// A platform's textures by handle: logical path and size, and the surfaces
/// of the project's palettes.
#[derive(Default)]
pub struct Textures {
    sprites: BTreeMap<u32, (String, (u32, u32))>,
    palettes: BTreeMap<u32, PaletteSurfaces>,
}

impl Textures {
    /// Every sprite of `manifest` as `platform` resolves it (its override
    /// over the shared master) and every palette. One that can't be read is
    /// left out: the bake is what reports it.
    pub fn load(assets_root: &Path, manifest: &Manifest, platform: Platform) -> Textures {
        let mut out = Textures::default();
        for (name, decl) in &manifest.sprites {
            let size = resolve_source(assets_root, platform, &decl.file)
                .ok()
                .and_then(|p| png_size(&p));
            if let Some(size) = size {
                out.insert(format!("sprites/{name}"), size);
            }
        }
        for name in manifest.palettes.keys() {
            let logical = format!("surfaces/{name}");
            let Ok((def, _)) = crate::palette::load_def(assets_root, manifest, &logical) else {
                continue;
            };
            let mut entries = [None; MAX_ENTRIES];
            for e in def.by_index() {
                let color = SpriteId(trino_core::asset_id(&e.color));
                entries[e.index as usize] = Some((color, e.uv_scale, e.project));
            }
            out.palettes.insert(
                trino_core::asset_id(&logical),
                PaletteSurfaces {
                    logical,
                    span_m: def.span_m,
                    entries,
                },
            );
        }
        out
    }

    /// [`drawn`], and for a palette mesh (a PC or Web bake) its surfaces.
    pub fn drawn<'a>(
        &self,
        mesh: Mesh<'a>,
        params: &ModelParams,
        materials: &[SubmeshSurface],
        layers: Option<&SurfaceLayers>,
        sets: &[Option<trino_core::Surface>],
    ) -> Vec<Drawn<'a>> {
        match mesh.surf_palette() {
            // The surfaces take the place of the draw's own textures.
            Some(id) => (self.palettes.get(&id.0))
                .map_or_else(Vec::new, |p| p.drawn(mesh, params, materials)),
            None => drawn(mesh, params, materials, layers, sets),
        }
    }

    /// The palette a mesh's surfaces come from, by its logical path.
    fn palette_of(&self, mesh: &Mesh) -> Option<&str> {
        let palette = self.palettes.get(&mesh.surf_palette()?.0)?;
        Some(&palette.logical)
    }

    pub fn insert(&mut self, logical: String, size: (u32, u32)) {
        self.sprites
            .insert(trino_core::asset_id(&logical), (logical, size));
    }

    pub fn get(&self, id: SpriteId) -> Option<(&str, (u32, u32))> {
        self.sprites.get(&id.0).map(|(n, s)| (n.as_str(), *s))
    }
}

/// A PNG's size from its header.
fn png_size(path: &Path) -> Option<(u32, u32)> {
    let file = std::fs::File::open(path).ok()?;
    let reader = png::Decoder::new(std::io::BufReader::new(file))
        .read_info()
        .ok()?;
    let info = reader.info();
    Some((info.width, info.height))
}

/// One textured submesh of a model on a platform.
#[derive(Clone, Debug, PartialEq)]
pub struct ModelSurface {
    pub platform: Platform,
    pub submesh: usize,
    pub use_: Use,
    pub texture: String,
    pub size: (u32, u32),
    pub spread: Spread,
    /// The target it is held to, and where it sits against it.
    pub target: Option<f32>,
    pub verdict: Option<Verdict>,
}

/// The surfaces of model `models/<name>` at scale 1 on each platform it bakes
/// for, as `model inspect` prints them. Empty for a model without textures.
pub fn model(
    assets_root: &Path,
    manifest: &Manifest,
    name: &str,
) -> Result<Vec<ModelSurface>, String> {
    let decl = manifest
        .models
        .get(name)
        .ok_or_else(|| format!("model `models/{name}` is not in the manifest"))?;
    let tolerance = manifest
        .art
        .as_ref()
        .map_or(DEFAULT_TOLERANCE, ArtDecl::tolerance);
    let mut out = Vec::new();
    let palettes = crate::palette::PaletteMemo::default();
    for platform in Platform::ALL {
        let target = Target::from(platform);
        if !decl.bakes_for(target) {
            continue;
        }
        let source = resolve_source(assets_root, platform, &decl.file)?;
        let opts = manifest.model_options(assets_root, platform, name, decl, &palettes)?;
        let blob = crate::bake_model(&source, &opts)?;
        let mesh = Mesh::from_tmdl(&blob).map_err(|e| format!("models/{name}: {e:?}"))?;
        let textures = Textures::load(assets_root, manifest, platform);
        for d in textures.drawn(mesh, &ModelParams::DEFAULT, &[], None, &[]) {
            let Some((texture, size)) = textures.get(d.texture) else {
                continue;
            };
            let Some(spread) = spread(&d, &Mat34::IDENTITY, size) else {
                continue;
            };
            let target = manifest
                .texel_target(&format!("models/{name}"), platform)
                .filter(|_| d.use_.judged());
            out.push(ModelSurface {
                platform,
                submesh: d.submesh,
                use_: d.use_,
                texture: texture.to_string(),
                size,
                spread,
                target,
                verdict: target.map(|t| texel_density::verdict(spread.median, t, tolerance)),
            });
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Scenes (`scene check`, `scene budget`, `texture report`, the Inspector).

/// The picture a platform's density is read on: the console's screen, and
/// 1080p on the PC and the Web.
pub fn reference_screen(platform: Platform) -> Vec2 {
    match platform {
        Platform::N64 => Vec2::new(320.0, 240.0),
        Platform::N3ds => Vec2::new(400.0, 240.0),
        Platform::Pc | Platform::Web => Vec2::new(1920.0, 1080.0),
    }
}

/// A scene camera ready to project with.
#[derive(Clone, Copy)]
struct View {
    view: Mat34,
    eye: Vec3,
    focal: f32,
    near: f32,
    screen: Vec2,
}

impl View {
    fn new(camera: &Camera3, screen: Vec2) -> View {
        let half = camera.fov_y * 0.5;
        View {
            view: camera.view(),
            eye: camera.eye,
            focal: trino_core::math3d::cos(half) / trino_core::math3d::sin(half) * screen.y * 0.5,
            near: camera.near_plane(),
            screen,
        }
    }

    /// Whether a sphere at `center` is in front of the near plane and
    /// inside the four sides.
    fn reaches(&self, center: Vec3, radius: f32) -> bool {
        let c = self.view.transform_point(center);
        let side = |off: f32, half: f32| {
            let past = off.abs() * self.focal - c.z * half;
            past <= radius * trino_core::math3d::sqrt(self.focal * self.focal + half * half)
        };
        c.z + radius > self.near && side(c.x, self.screen.x * 0.5) && side(c.y, self.screen.y * 0.5)
    }

    /// The pixels triangle `world` covers (0 when none: behind, outside or
    /// facing away) and the view depth of its nearest visible point.
    fn cover(&self, world: [Vec3; 3], double_sided: bool) -> Option<(f32, f32)> {
        if !double_sided {
            let n = (world[1] - world[0]).cross(world[2] - world[0]);
            if n.dot(self.eye - world[0]) <= 0.0 {
                return None;
            }
        }
        // Clipped to the near plane in view space, then to the picture.
        let v = world.map(|p| self.view.transform_point(p));
        let mut near = Vec::with_capacity(4);
        for i in 0..3 {
            let (a, b) = (v[i], v[(i + 1) % 3]);
            if a.z > self.near {
                near.push(a);
            }
            if (a.z > self.near) != (b.z > self.near) {
                let t = (self.near - a.z) / (b.z - a.z);
                near.push(a + (b - a) * t);
            }
        }
        if near.len() < 3 {
            return None;
        }
        let depth = near.iter().fold(f32::MAX, |d, p| d.min(p.z)).max(self.near);
        let mut poly: Vec<Vec2> = near
            .iter()
            .map(|p| {
                let k = self.focal / p.z.max(self.near);
                Vec2::new(self.screen.x * 0.5 + p.x * k, self.screen.y * 0.5 - p.y * k)
            })
            .collect();
        let (w, h) = (self.screen.x, self.screen.y);
        // The four edges as `(nx, ny, d)`: inside where n·p + d >= 0.
        for (nx, ny, d) in [
            (1.0, 0.0, 0.0),
            (-1.0, 0.0, w),
            (0.0, 1.0, 0.0),
            (0.0, -1.0, h),
        ] {
            let side = |p: Vec2| nx * p.x + ny * p.y + d;
            let mut out = Vec::with_capacity(poly.len() + 1);
            for i in 0..poly.len() {
                let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
                let (sa, sb) = (side(a), side(b));
                if sa >= 0.0 {
                    out.push(a);
                }
                if (sa >= 0.0) != (sb >= 0.0) {
                    let t = sa / (sa - sb);
                    out.push(Vec2::new(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t));
                }
            }
            poly = out;
            if poly.len() < 3 {
                return None;
            }
        }
        let mut twice = 0.0f32;
        for i in 0..poly.len() {
            let (a, b) = (poly[i], poly[(i + 1) % poly.len()]);
            twice += a.x * b.y - b.x * a.y;
        }
        let area = twice.abs() * 0.5;
        (area > 0.0).then_some((area, depth))
    }
}

/// One textured surface of a scene's entity on one platform.
#[derive(Clone, Debug, PartialEq)]
pub struct Surface {
    pub entity: String,
    pub model: String,
    pub submesh: usize,
    pub use_: Use,
    pub texture: String,
    pub size: (u32, u32),
    /// The palette (`surfaces/<name>`) a [`Use::Entry`] is a surface of.
    pub palette: Option<String>,
    pub spread: Spread,
    pub target: Option<f32>,
    pub verdict: Option<Verdict>,
    /// Pixels of the reference screen it covers, from the camera that shows
    /// it most (hidden surfaces are not taken out).
    pub screen_px: f32,
    /// Screen pixels per texel at its nearest visible point over every
    /// camera, 0 when no camera shows it: at 0.5 and below no view samples
    /// the texture's top mip level.
    pub px_per_texel: f32,
    /// Repeats of the texture across the surface's coordinates, the larger
    /// of U and V: above 1 it tiles.
    pub tiles: f32,
}

/// The extent of `d`'s texture coordinates, in repeats.
fn tiles(d: &Drawn, matrix: &Mat34) -> f32 {
    let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
    for t in 0..d.mesh.index_count / 3 {
        let Some((_, uv, _)) = triangle_of(d, matrix, t) else {
            continue;
        };
        for uv in uv {
            for (k, v) in [uv.x, uv.y].into_iter().enumerate() {
                lo[k] = lo[k].min(v);
                hi[k] = hi[k].max(v);
            }
        }
    }
    (hi[0] - lo[0]).max(hi[1] - lo[1]).max(0.0)
}

/// Every textured surface of a scene on one platform.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneSurfaces {
    pub surfaces: Vec<Surface>,
    pub tolerance: f32,
    /// `[art] max_texture` of the platform: no advice goes past it.
    pub max_texture: Option<u32>,
    /// Spreads worked out: one per mesh, surface and linear matrix,
    /// whatever the number of entities that draw it.
    pub spreads_measured: usize,
    /// Surfaces no camera's frustum reaches, by their bounding sphere.
    pub culled: usize,
}

impl SceneSurfaces {
    /// The judged surfaces outside their target, worst first: the most
    /// screen covered, then by name.
    pub fn off_target(&self) -> Vec<&Surface> {
        let mut out: Vec<&Surface> = self
            .surfaces
            .iter()
            .filter(|s| matches!(s.verdict, Some(Verdict::Under | Verdict::Over)))
            .collect();
        out.sort_by(|a, b| {
            b.screen_px
                .total_cmp(&a.screen_px)
                .then_with(|| a.entity.cmp(&b.entity))
                .then_with(|| (a.submesh, a.use_).cmp(&(b.submesh, b.use_)))
        });
        out
    }

    /// [`off_target`](Self::off_target) gathered by what one change would
    /// fix: a model's submesh, its texture and on which side of the target
    /// it falls. Worst group first, each group's worst surface first.
    pub fn off_target_by_model(&self) -> Vec<Vec<&Surface>> {
        let mut at = BTreeMap::new();
        let mut out: Vec<Vec<&Surface>> = Vec::new();
        for s in self.off_target() {
            let over = s.verdict == Some(Verdict::Over);
            let key = (&s.model, s.submesh, s.use_, &s.texture, over);
            let i = *at.entry(key).or_insert_with(|| {
                out.push(Vec::new());
                out.len() - 1
            });
            out[i].push(s);
        }
        out
    }

    /// The first `limit` of [`off_target`](Self::off_target) with each one's
    /// line and resizing help. `periods` answers how often a texture's picture
    /// repeats within itself ([`Periods`]); it is asked once per texture, and
    /// only for a surface above its target.
    pub fn report_lines(&self, limit: usize, periods: &dyn Fn(&str) -> (u32, u32)) -> Vec<String> {
        let some = self.off_target().into_iter().take(limit);
        self.lines(some.map(|s| (s, 1)), periods)
    }

    /// The first `limit` of [`off_target_by_model`](Self::off_target_by_model),
    /// one line each, as `scene check` and `scene budget` print them: the
    /// worst surface's [line](Self::report_lines), and how many it stands for.
    pub fn model_lines(&self, limit: usize, periods: &dyn Fn(&str) -> (u32, u32)) -> Vec<String> {
        let groups = self.off_target_by_model().into_iter().take(limit);
        self.lines(groups.map(|g| (g[0], g.len())), periods)
    }

    fn lines<'s>(
        &'s self,
        surfaces: impl Iterator<Item = (&'s Surface, usize)>,
        periods: &dyn Fn(&str) -> (u32, u32),
    ) -> Vec<String> {
        let mut asked = BTreeMap::<&str, (u32, u32)>::new();
        surfaces
            .map(|(s, n)| {
                let p = match s.verdict {
                    // (A palette's surface is not cut down on its own.)
                    Some(Verdict::Over) if s.palette.is_none() => *asked
                        .entry(s.texture.as_str())
                        .or_insert_with(|| periods(&s.texture)),
                    _ => (1, 1),
                };
                let help = s.advice(p, self.tolerance, self.max_texture);
                let line = format!("{}; {help}", s.describe(self.tolerance));
                match n {
                    1 => line,
                    n => format!("{line} (the worst of {n} surfaces)"),
                }
            })
            .collect()
    }

    /// The surfaces of the entity named `name` (a draw's name).
    pub fn of<'s>(&'s self, name: &'s str) -> impl Iterator<Item = &'s Surface> {
        self.surfaces.iter().filter(move |s| s.entity == name)
    }
}

/// The textured surfaces of `scene` on `target` (a platform or a console's
/// expanded tier, with its variants): every drawn model with its materials
/// and scale, seen by the scene's cameras (the environment's and each camera
/// entity). `meshes` gives the target's baked bytes of a model.
pub fn scene_surfaces<'m>(
    scene: &Scene,
    lib: &Library,
    manifest: &Manifest,
    target: Target,
    textures: &Textures,
    meshes: &dyn Fn(ModelId) -> Option<&'m [u8]>,
) -> SceneSurfaces {
    measure(scene, lib, manifest, target, textures, meshes, None)
}

/// [`scene_surfaces`] of the entity at `owner` only (the Inspector's
/// selection; a prefab instance with all its parts): the scene's cameras
/// still see them.
pub fn entity_surfaces<'m>(
    scene: &Scene,
    lib: &Library,
    manifest: &Manifest,
    target: Target,
    textures: &Textures,
    meshes: &dyn Fn(ModelId) -> Option<&'m [u8]>,
    owner: &[usize],
) -> SceneSurfaces {
    measure(scene, lib, manifest, target, textures, meshes, Some(owner))
}

/// What one surface measures whatever its translation: the model, the
/// submesh, the use, the texture, its repeats and the matrix's linear part.
type SpreadKey = (u32, usize, Use, u32, u32, [u32; 9]);

struct Measured {
    spread: Spread,
    tiles: f32,
    /// Each triangle's texels per meter along its sparser axis (0 when it
    /// has none) and its share ([`triangle_of`]; 0 when none of it is the
    /// surface's).
    along: Vec<(f32, f32)>,
}

fn measure_spread(d: &Drawn, matrix: &Mat34, size: (u32, u32)) -> Option<Measured> {
    let mut linear = *matrix;
    for row in &mut linear.m {
        row[3] = 0.0;
    }
    let spread = spread(d, &linear, size)?;
    let along = (0..d.mesh.index_count / 3)
        .map(|t| {
            triangle_of(d, &linear, t).map_or((0.0, 0.0), |(world, uv, share)| {
                let m = texel_density::triangle(world, uv, size);
                (m.map_or(0.0, |m| m.along_u.min(m.along_v)), share)
            })
        })
        .collect();
    Some(Measured {
        spread,
        tiles: tiles(d, &linear),
        along,
    })
}

/// The mesh's bounding sphere in the world. The radius grows by the
/// matrix's Frobenius norm, which no direction stretches past.
fn sphere(mesh: &Mesh, matrix: &Mat34) -> Option<(Vec3, f32)> {
    let (center, radius) = mesh.bounds()?;
    let squares: f32 = matrix
        .m
        .iter()
        .flat_map(|row| &row[..3])
        .map(|v| v * v)
        .sum();
    Some((
        matrix.transform_point(center),
        radius * trino_core::math3d::sqrt(squares),
    ))
}

fn measure<'m>(
    scene: &Scene,
    lib: &Library,
    manifest: &Manifest,
    target_of: Target,
    textures: &Textures,
    meshes: &dyn Fn(ModelId) -> Option<&'m [u8]>,
    only: Option<&[usize]>,
) -> SceneSurfaces {
    let platform = Platform::of(target_of);
    let resolved = resolve_for(scene, lib, 0.0, target_of);
    let screen = reference_screen(platform);
    let mut views = vec![View::new(&scene.environment.core_camera(), screen)];
    views.extend(
        resolved
            .items
            .iter()
            .filter_map(|i| i.camera.map(|c| View::new(&c.at(&i.matrix), screen))),
    );
    let art = manifest.art.as_ref();
    let tolerance = art.map_or(DEFAULT_TOLERANCE, ArtDecl::tolerance);
    let mut out = SceneSurfaces {
        tolerance,
        max_texture: art.and_then(|a| a.max_texture(platform)),
        ..SceneSurfaces::default()
    };
    let mut measured = BTreeMap::<SpreadKey, Option<Measured>>::new();
    for item in &resolved.items {
        if only.is_some_and(|path| item.owner != path) {
            continue;
        }
        let Some((id, model)) = &item.model else {
            continue;
        };
        let Some(mesh) = meshes(*id).and_then(|b| Mesh::from_tmdl(b).ok()) else {
            continue;
        };
        let m = item.matrix.m;
        let linear: [u32; 9] = std::array::from_fn(|i| m[i / 3][i % 3].to_bits());
        let layers = item.surface.and_then(|s| s.layers);
        for d in textures.drawn(
            mesh,
            &item.params,
            &item.surfaces,
            layers.as_ref(),
            &item.sets,
        ) {
            let Some((texture, size)) = textures.get(d.texture) else {
                continue;
            };
            let key = (
                id.0,
                d.submesh,
                d.use_,
                d.texture.0,
                d.uv_scale.to_bits(),
                linear,
            );
            let spreads = &mut out.spreads_measured;
            let Some(own) = measured.entry(key).or_insert_with(|| {
                *spreads += 1;
                measure_spread(&d, &item.matrix, size)
            }) else {
                continue;
            };
            let bounds = sphere(&d.mesh, &item.matrix);
            let seeing: Vec<usize> = (0..views.len())
                .filter(|&v| bounds.is_none_or(|(c, r)| views[v].reaches(c, r)))
                .collect();
            out.culled += usize::from(seeing.is_empty());
            let mut area = vec![0.0f32; seeing.len()];
            let mut px_per_texel = 0.0f32;
            if !seeing.is_empty() {
                for (t, &(along, share)) in own.along.iter().enumerate() {
                    let Some((world, _, _)) = triangle_of(&d, &item.matrix, t) else {
                        continue;
                    };
                    for (&v, sum) in seeing.iter().zip(&mut area) {
                        let v = &views[v];
                        if let Some((px, depth)) = v.cover(world, d.double_sided) {
                            *sum += px * share;
                            if along > 0.0 {
                                px_per_texel = px_per_texel.max(v.focal / depth / along);
                            }
                        }
                    }
                }
            }
            let target = manifest
                .texel_target(model, platform)
                .filter(|_| d.use_.judged());
            out.surfaces.push(Surface {
                entity: item.name.clone(),
                model: model.clone(),
                submesh: d.submesh,
                use_: d.use_,
                texture: texture.to_string(),
                size,
                palette: d
                    .entry
                    .and_then(|_| textures.palette_of(&d.mesh))
                    .map(str::to_string),
                spread: own.spread,
                target,
                verdict: target.map(|t| texel_density::verdict(own.spread.median, t, tolerance)),
                screen_px: area.into_iter().fold(0.0, f32::max),
                px_per_texel,
                tiles: own.tiles,
            });
        }
    }
    out
}

impl Surface {
    /// `crate (models/crate submesh 0, base sprites/planks 32x32): 16 px/m,
    /// target 64 (±25 %), under, 1234 px on screen`.
    pub fn describe(&self, tolerance: f32) -> String {
        let of = (self.palette.as_ref()).map_or_else(String::new, |p| format!(" of {p}"));
        format!(
            "{} ({} submesh {}, {}{of} {} {}x{}): {:.0} px/m, target {:.0} (±{:.0} %), {}, \
             {:.0} px on screen, overdraw included",
            self.entity,
            self.model,
            self.submesh,
            self.use_.label(),
            self.texture,
            self.size.0,
            self.size.1,
            self.spread.median,
            self.target.unwrap_or(0.0),
            tolerance * 100.0,
            self.verdict.map_or("not judged", Verdict::label),
            self.screen_px,
        )
    }

    /// What would bring it to its target. `periods` is how often the
    /// picture repeats within itself ([`periods`]). Tiling is offered only
    /// where the surface already tiles (an unwrap or an atlas can't be
    /// repeated), and no size past `max_texture`.
    pub fn advice(&self, periods: (u32, u32), tolerance: f32, max_texture: Option<u32>) -> String {
        let Some(target) = self.target else {
            return String::new();
        };
        let (w, h) = self.size;
        let px = self.spread.median;
        let tiles = self.tiles > 1.05;
        if let Some(palette) = &self.palette
            && px > 0.0
        {
            return self.surface_advice(palette, target, tolerance, max_texture);
        }
        match texel_density::verdict(px, target, tolerance) {
            Verdict::Ok => String::new(),
            Verdict::Over => {
                let mut out = Vec::new();
                if let Some(((sw, sh), got)) = smaller_size(self.size, px, target) {
                    out.push(format!("{sw}x{sh} at the same tiling gives {got:.0} px/m"));
                }
                if tiles {
                    out.push(format!(
                        "{w}x{h} repeated {:.1} times less often gives {target:.0} px/m",
                        px / target
                    ));
                }
                if periods.0 > 1 || periods.1 > 1 {
                    out.push(format!(
                        "its picture repeats {}x{} within itself: {}x{} tiled that much more \
                         often is the same picture",
                        periods.0,
                        periods.1,
                        w / periods.0.max(1),
                        h / periods.1.max(1)
                    ));
                }
                if out.is_empty() {
                    return "no halving lands closer: give it less of the texture in its UVs"
                        .into();
                }
                out.join(", or ")
            }
            Verdict::Under if px <= 0.0 => "its UVs are collapsed: unwrap it".into(),
            Verdict::Under => {
                // The smallest power of two that lands within the tolerance.
                let mut bigger = 2u32;
                while px * (bigger as f32) < target * (1.0 - tolerance) && bigger < 1 << 16 {
                    bigger *= 2;
                }
                let (bw, bh) = (w.saturating_mul(bigger), h.saturating_mul(bigger));
                let past = max_texture.filter(|&limit| bw.max(bh) > limit);
                let again = format!(
                    "tile it {:.1} times more often (no new memory)",
                    target / px
                );
                match (tiles, past) {
                    (true, Some(_)) => again,
                    (true, None) => format!("{again}, or paint it {bw}x{bh}"),
                    (false, None) => format!("paint it {bw}x{bh}"),
                    (false, Some(limit)) => format!(
                        "it needs {bw}x{bh}, past max_texture {limit}: split it over more \
                         textures, or give the model its own texel_density"
                    ),
                }
            }
        }
    }
}

impl Surface {
    /// [`advice`](Self::advice) for a palette's surface: its textures have
    /// the size of every other, and its `uv_scale` is its own.
    fn surface_advice(
        &self,
        palette: &str,
        target: f32,
        tolerance: f32,
        max_texture: Option<u32>,
    ) -> String {
        let px = self.spread.median;
        match texel_density::verdict(px, target, tolerance) {
            Verdict::Ok => String::new(),
            Verdict::Over => {
                let mut out = format!("lower its `uv_scale` {:.1} times", px / target);
                if let Some(((w, h), got)) = smaller_size(self.size, px, target) {
                    out.push_str(&format!(
                        ", or make every texture of {palette} {w}x{h} ({got:.0} px/m here)"
                    ));
                }
                out
            }
            Verdict::Under => {
                let raise = format!(
                    "raise its `uv_scale` {:.1} times (no new memory)",
                    target / px
                );
                let mut bigger = 2u32;
                while px * (bigger as f32) < target * (1.0 - tolerance) && bigger < 1 << 16 {
                    bigger *= 2;
                }
                let (w, h) = (
                    self.size.0.saturating_mul(bigger),
                    self.size.1.saturating_mul(bigger),
                );
                match max_texture.filter(|&limit| w.max(h) > limit) {
                    Some(_) => raise,
                    None => format!("{raise}, or make every texture of {palette} {w}x{h}"),
                }
            }
        }
    }
}

/// [`periods_of`] once per platform and texture.
#[derive(Default)]
pub struct Periods {
    known: BTreeMap<(&'static str, String), (u32, u32)>,
    /// Masters decoded.
    pub decodes: usize,
}

impl Periods {
    pub fn get(
        &mut self,
        assets_root: &Path,
        manifest: &Manifest,
        logical: &str,
        platform: Platform,
    ) -> (u32, u32) {
        let decodes = &mut self.decodes;
        *self
            .known
            .entry((platform.key(), logical.to_string()))
            .or_insert_with(|| {
                *decodes += 1;
                periods_of(assets_root, manifest, logical, platform)
            })
    }
}

/// [`periods`] of `sprites/<name>` as `platform` resolves it; `(1, 1)` when
/// its master can't be read.
pub fn periods_of(
    assets_root: &Path,
    manifest: &Manifest,
    logical: &str,
    platform: Platform,
) -> (u32, u32) {
    crate::texture::master(assets_root, manifest, logical, platform)
        .map_or((1, 1), |(_, m)| periods(&m.rgba, m.width, m.height))
}

/// A platform's models and textures of a project, baked in memory: what the
/// command-line tools measure scenes with.
pub struct ProjectArt {
    pub target: Target,
    pub textures: Textures,
    models: BTreeMap<u32, Vec<u8>>,
}

impl ProjectArt {
    /// A model that fails to bake is left out: the bake reports it.
    pub fn load(assets_root: &Path, manifest: &Manifest, target: Target) -> ProjectArt {
        let platform = Platform::of(target);
        let palettes = crate::palette::PaletteMemo::default();
        let models = manifest
            .models
            .iter()
            .filter(|(_, d)| d.bakes_for(target))
            .filter_map(|(name, d)| {
                let source = resolve_source(assets_root, platform, &d.file).ok()?;
                let opts = manifest.model_options(assets_root, platform, name, d, &palettes);
                let blob = crate::bake_model(&source, &opts.ok()?).ok()?;
                Some((trino_core::asset_id(&format!("models/{name}")), blob))
            })
            .collect();
        ProjectArt {
            target,
            textures: Textures::load(assets_root, manifest, platform),
            models,
        }
    }

    pub fn scene(&self, scene: &Scene, lib: &Library, manifest: &Manifest) -> SceneSurfaces {
        scene_surfaces(scene, lib, manifest, self.target, &self.textures, &|id| {
            self.models.get(&id.0).map(Vec::as_slice)
        })
    }
}

// ---------------------------------------------------------------------------
// Resizing help.

/// How a texture above its target could be cut down: the size that lands
/// closest to the target at the same tiling, with the density it gives, or
/// `None` when no halving lands closer than the size it has.
pub fn smaller_size(size: (u32, u32), px_per_m: f32, target: f32) -> Option<((u32, u32), f32)> {
    let (mut size, mut px) = (size, px_per_m);
    let mut halved = false;
    // Halving lands closer (in ratio) while px² > 2·target².
    while px * px > 2.0 * target * target && size.0 > 1 && size.1 > 1 {
        size = (size.0 / 2, size.1 / 2);
        px *= 0.5;
        halved = true;
    }
    halved.then_some((size, px))
}

/// How many times a picture holds itself along each axis: `(2, 1)` when its
/// left half equals its right one. Such a texture shrunk to one period and
/// tiled that many times as often is the same picture.
pub fn periods(rgba: &[u8], width: u32, height: u32) -> (u32, u32) {
    let (w, h) = (width as usize, height as usize);
    if rgba.len() != w * h * 4 || w == 0 || h == 0 {
        return (1, 1);
    }
    let mut px = w;
    while px % 2 == 0 {
        let half = px / 2;
        let same = rgba
            .chunks_exact(w * 4)
            .all(|row| row[..(w - half) * 4] == row[half * 4..]);
        if !same {
            break;
        }
        px = half;
    }
    let mut py = h;
    while py % 2 == 0 {
        let half = py / 2;
        if rgba[..(h - half) * w * 4] != rgba[half * w * 4..] {
            break;
        }
        py = half;
    }
    ((w / px) as u32, (h / py) as u32)
}

// ---------------------------------------------------------------------------
// The texture budget (`texture report`).

/// A texture longer than `[art] max_texture`.
#[derive(Clone, Debug, PartialEq)]
pub struct Oversize {
    pub platform: Platform,
    pub texture: String,
    pub size: (u32, u32),
    pub limit: u32,
}

/// A texture on 3D surfaces whose top mip level no camera of the scenes
/// samples: it could be smaller. A palette's surfaces are one here, by the
/// palette's name: its textures have one size.
#[derive(Clone, Debug, PartialEq)]
pub struct Unseen {
    pub platform: Platform,
    pub texture: String,
    pub size: (u32, u32),
    /// The most screen pixels one texel covers in any view.
    pub px_per_texel: f32,
    /// The largest power-of-two cut that still has a texel per pixel or more.
    pub enough: (u32, u32),
}

/// The textures a set of loaded groups holds against the budget.
#[derive(Clone, Debug, PartialEq)]
pub struct Total {
    pub platform: Platform,
    /// `boot`, `boot + <group>` or a scene's path.
    pub name: String,
    pub bytes: u64,
    pub budget: u64,
}

impl Total {
    pub fn over(&self) -> bool {
        self.bytes > self.budget
    }
}

/// What `[art]` adds to `texture report`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ArtReport {
    pub over_max: Vec<Oversize>,
    pub unseen: Vec<Unseen>,
    pub totals: Vec<Total>,
}

/// A size cut in half while a texel still covers at most half a pixel.
fn enough_size(size: (u32, u32), px_per_texel: f32) -> (u32, u32) {
    let ((mut w, mut h), mut r) = (size, px_per_texel);
    while r > 0.0 && r <= 0.5 && w > 1 && h > 1 {
        (w, h) = (w / 2, h / 2);
        r *= 2.0;
    }
    (w, h)
}

/// The `[art]` checks of the project at `root` on `platforms` over the
/// textures `entries` measured: sizes over `max_texture`, textures larger
/// than any camera of the scenes can use, and what boot, each asset group and
/// each scene holds against `texture_budget_mb`. Empty without `[art]`.
pub fn art_report(
    root: &Path,
    manifest: &Manifest,
    platforms: &[Platform],
    entries: &[crate::texture::TextureEntry],
) -> ArtReport {
    let mut out = ArtReport::default();
    let Some(art) = &manifest.art else {
        return out;
    };
    let assets = root.join("assets");
    let lib = Library::load(root);
    let scenes: Vec<(String, Scene)> = crate::scene_check::scene_files(root)
        .iter()
        .filter_map(|p| {
            let name = p.strip_prefix(root).unwrap_or(p).display().to_string();
            Some((name.replace('\\', "/"), Scene::load(p).ok()?))
        })
        .collect();
    for &platform in platforms {
        let of = |logical: &str| {
            entries
                .iter()
                .find(|e| e.logical == logical)
                .and_then(|e| e.platforms.iter().find(|(p, _)| *p == platform))
                .and_then(|(_, r)| r.as_ref().ok())
        };
        if let Some(limit) = art.max_texture(platform) {
            for e in entries {
                if let Some(r) = of(&e.logical)
                    && r.width.max(r.height) > limit
                {
                    out.over_max.push(Oversize {
                        platform,
                        texture: e.logical.clone(),
                        size: (r.width, r.height),
                        limit,
                    });
                }
            }
        }
        if !scenes.is_empty() {
            let project = ProjectArt::load(&assets, manifest, platform.into());
            // Per texture: the most pixels a texel of it covers anywhere.
            let mut closest = BTreeMap::<String, ((u32, u32), f32)>::new();
            for (_, scene) in &scenes {
                for s in project.scene(scene, &lib, manifest).surfaces {
                    // A detail layer is denser than the view on purpose.
                    if !s.use_.judged() {
                        continue;
                    }
                    let name = s.palette.unwrap_or(s.texture);
                    let c = closest.entry(name).or_insert((s.size, 0.0));
                    c.1 = c.1.max(s.px_per_texel);
                }
            }
            for (texture, (size, px_per_texel)) in closest {
                let enough = enough_size(size, px_per_texel);
                if enough != size {
                    out.unseen.push(Unseen {
                        platform,
                        texture,
                        size,
                        px_per_texel,
                        enough,
                    });
                }
            }
        }
        if let Some(budget) = art.budget_bytes(platform) {
            // What is loaded with `groups` beside boot.
            let held = |groups: &[String]| -> u64 {
                entries
                    .iter()
                    .filter(|e| {
                        manifest
                            .groups_of(&e.logical)
                            .iter()
                            .any(|g| g == crate::groups::BOOT || groups.contains(g))
                    })
                    .filter_map(|e| of(&e.logical))
                    .map(|r| r.memory_bytes)
                    .sum()
            };
            let mut total = |name: String, groups: &[String]| {
                out.totals.push(Total {
                    platform,
                    name,
                    bytes: held(groups),
                    budget,
                })
            };
            total(crate::groups::BOOT.to_string(), &[]);
            for g in manifest.group_names().into_iter().skip(1) {
                total(format!("boot + {g}"), std::slice::from_ref(&g));
            }
            for (name, scene) in &scenes {
                total(name.clone(), &crate::groups::scene_groups(scene));
            }
        }
    }
    out
}
