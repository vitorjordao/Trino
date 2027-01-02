//! `assets/manifest.toml` parsing and format validation rules.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use trino_core::mip::MipAlpha;

use crate::texture::TexKind;

/// A bake target. Mirrors the engine's platforms.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Platform {
    Pc,
    N64,
    N3ds,
    /// A web browser (issue #47): the PC's content, KTX2 textures. Where
    /// the manifest or the overrides say nothing about the Web, it takes
    /// the PC's choice (a model's `platforms`, `assets/pc/` overrides).
    Web,
}

impl From<Platform> for trino_scene::Target {
    fn from(p: Platform) -> Self {
        p.target()
    }
}

impl Platform {
    pub const ALL: [Platform; 4] = [Platform::Pc, Platform::N64, Platform::N3ds, Platform::Web];

    /// The build platform a scene target runs in (a hardware tier runs in
    /// its console's build).
    pub fn of(target: trino_scene::Target) -> Platform {
        match target.base() {
            trino_scene::Target::N64 => Platform::N64,
            trino_scene::Target::N3ds => Platform::N3ds,
            trino_scene::Target::Web => Platform::Web,
            _ => Platform::Pc,
        }
    }

    /// The scene target of this build on `tier` hardware (the N64 with the
    /// Expansion Pak, the New 3DS; the PC and the Web have one tier).
    pub fn target_on(self, tier: trino_core::HwTier) -> trino_scene::Target {
        self.target().with_tier(tier)
    }

    /// The hardware tiers a build of this platform holds data for: both
    /// on the consoles, the base one on the PC and the Web.
    pub fn tiers(self) -> &'static [trino_core::HwTier] {
        match self {
            Platform::N64 | Platform::N3ds => &trino_core::HwTier::ALL,
            Platform::Pc | Platform::Web => &[trino_core::HwTier::Base],
        }
    }

    /// The scene crate's name for this platform (variants resolve by it).
    pub fn target(self) -> trino_scene::Target {
        match self {
            Platform::Pc => trino_scene::Target::Pc,
            Platform::N64 => trino_scene::Target::N64,
            Platform::N3ds => trino_scene::Target::N3ds,
            Platform::Web => trino_scene::Target::Web,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Platform::Pc => "pc",
            Platform::N64 => "n64",
            Platform::N3ds => "3ds",
            Platform::Web => "web",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pc" => Some(Platform::Pc),
            "n64" => Some(Platform::N64),
            "3ds" | "n3ds" => Some(Platform::N3ds),
            "web" => Some(Platform::Web),
            _ => None,
        }
    }

    /// The platform whose choices this one takes where it has none of its
    /// own: the PC for the Web.
    pub fn fallback(self) -> Option<Platform> {
        match self {
            Platform::Web => Some(Platform::Pc),
            _ => None,
        }
    }

    /// Texture formats this platform can represent (`"auto"` is accepted
    /// besides them: `crate::texture::choose`).
    pub fn supported_texture_formats(self) -> &'static [&'static str] {
        match self {
            // BCn where the GPU samples it (`crate::texture::BcFormat`);
            // the runner decodes to RGBA8 on a GPU without BC.
            Platform::Pc => &["RGBA8", "BC1", "BC3", "BC7"],
            // libdragon mksprite formats that fit typical TMEM budgets. I4/I8
            // (intensity, alpha = intensity) suit white masks tinted at draw
            // time — fonts, UI panels — and upload no palette per blit.
            Platform::N64 => &["CI4", "CI8", "RGBA5551", "I4", "I8"],
            // The PICA200's formats (`tex3ds -f`, `crate::texture`): ETC1
            // is 4 bits a texel, ETC1A4 8 with 4-bit alpha; L8/LA8 are gray,
            // A8 a white mask (the shim tints it).
            Platform::N3ds => &[
                "RGBA8", "RGB565", "RGBA5551", "RGBA4", "LA8", "L8", "A8", "ETC1", "ETC1A4",
            ],
            // KTX2 files of Basis Universal data, transcoded in the browser
            // to BC, ETC2 or ASTC (`crate::texture::ktx2`), or RGBA8.
            Platform::Web => &["RGBA8", "KTX2-ETC1S", "KTX2-UASTC"],
        }
    }

    /// Format used when the manifest does not declare one for this
    /// platform: `auto` (the smallest format that keeps the texture's
    /// `quality`) on the PC, the 3DS and the Web.
    pub fn default_texture_format(self) -> Option<&'static str> {
        match self {
            Platform::Pc | Platform::Web => Some("auto"),
            // The N64 has no safe default: the developer must choose the
            // TMEM trade-off explicitly (`auto` included).
            Platform::N64 => None,
            Platform::N3ds => Some("auto"),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub version: u32,
    #[serde(default)]
    pub sprites: BTreeMap<String, SpriteDecl>,
    #[serde(default)]
    pub sounds: BTreeMap<String, SoundDecl>,
    /// Like sounds, but baked with loop metadata (N64) and played on the
    /// music channel. Logical paths are `music/<name>`.
    #[serde(default)]
    pub music: BTreeMap<String, SoundDecl>,
    /// 3D models: glTF masters baked to the portable TMDL format.
    /// Logical paths are `models/<name>`.
    #[serde(default)]
    pub models: BTreeMap<String, ModelDecl>,
    /// Bitmap fonts (PNG glyph grid or TTF) → atlas sprite + glyph table.
    /// Logical paths are `fonts/<name>`.
    #[serde(default)]
    pub fonts: BTreeMap<String, crate::font::FontDecl>,
    /// Raw data delivered byte-for-byte on every target
    /// (`Platform::blob`). Logical paths are `blobs/<name>`.
    #[serde(default)]
    pub blobs: BTreeMap<String, BlobDecl>,
    /// Editor scenes baked to `TSCN` blobs for runtime loading
    /// (`trino_core::scene::BakedScene`). Logical paths are `scenes/<name>`;
    /// `file` is relative to the **project root** (`scenes/x.scene.ron`).
    #[serde(default)]
    pub scenes: BTreeMap<String, BlobDecl>,
    /// Particle effects (`*.particles.ron`, relative to `assets/shared/` or
    /// an override) baked per platform to `TPFX` blobs with that platform's
    /// particle cap (`trino_core::particles::Effect`). Logical paths are
    /// `particles/<name>`.
    #[serde(default)]
    pub particles: BTreeMap<String, BlobDecl>,
    /// Color-grading LUTs (issue #64, `crate::lut`): a strip `.png` (n²×n)
    /// or a `.cube`, relative to `assets/shared/` (or an override), baked
    /// to `TLUT` blobs for the PC and the Web (`trino_core::post::Lut`;
    /// `PostSettings::grading`). The consoles get none: the assets that
    /// name one (`grading = "luts/<name>"`) are graded by their bake.
    /// Logical paths are `luts/<name>`.
    #[serde(default)]
    pub luts: BTreeMap<String, BlobDecl>,
    /// Surface palettes (issue #367, `crate::palette`): the surfaces one
    /// material holds. Logical paths are `surfaces/<name>`; `file` is
    /// relative to `assets/` (`surfaces/<name>.palette.ron`).
    #[serde(default)]
    pub palettes: BTreeMap<String, PaletteDecl>,
    /// Tuning tables (issue #184, `crate::tuning`): RON files written as
    /// Rust constants and, with `live = true`, baked for the PC to
    /// `tuning/<name>` blobs a running game follows.
    #[serde(default)]
    pub tuning: BTreeMap<String, crate::tuning::TuningDecl>,
    /// Asset groups (issue #56, `crate::groups`): `[groups.level1]` with an
    /// optional per-platform `compression`. `boot` needs no table.
    #[serde(default)]
    pub groups: BTreeMap<String, crate::groups::GroupDecl>,
    /// The RAM the engine and the game hold besides the assets, per
    /// platform (`crate::memory`, strict mode and `assets report`).
    #[serde(default)]
    pub memory: Option<crate::memory::MemoryDecl>,
    /// Localization (issue #59, `crate::i18n`): the default and shipped
    /// languages, glyph subsetting, per-language font atlases.
    #[serde(default)]
    pub i18n: Option<crate::i18n::I18nDecl>,
    /// Project-wide asset policy (`[assets]`): allowed SPDX licenses for
    /// outside assets (`crate::origin`, issue #403).
    #[serde(default)]
    pub assets: Option<crate::origin::AssetsPolicy>,
    /// What the project's art is held to (`[art]`, `crate::texel`, issue
    /// #363): texel density, the largest texture and the texture budget.
    #[serde(default)]
    pub art: Option<crate::texel::ArtDecl>,
    /// What a package's content profile left out (`crate::profile`); empty
    /// without one.
    #[serde(skip)]
    pub left_out: crate::profile::LeftOut,
}

/// One `[palettes.<name>]` table.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PaletteDecl {
    /// The `.palette.ron`, relative to `assets/`.
    pub file: String,
    /// Where this asset came from (`crate::origin`, issue #403). Read by
    /// tools only: never affects baked bytes or the bake record.
    #[serde(default)]
    pub origin: crate::origin::OriginField,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BlobDecl {
    /// Source file: relative to `assets/shared/` (or a platform override)
    /// for `[blobs.*]`, to the project root for `[scenes.*]`.
    pub file: String,
    /// The asset groups it is in (`crate::groups`); default `["boot"]`.
    #[serde(default)]
    pub groups: Vec<String>,
    /// `[scenes.*]` only: the consoles' bake grades the scene's clear,
    /// light, ambient and fog colors through its `post.grading` LUT (issue
    /// #64), the mood a PC or Web build gets from the post stack.
    #[serde(default)]
    pub bake_grading: bool,
    /// `[scenes.*]` only: `false` bakes the scene's products (issue #381)
    /// and no TSCN, for a game that ships exported code.
    #[serde(default = "yes")]
    pub blob: bool,
    /// Where this asset came from (`crate::origin`, issue #403). Read by tools
    /// only: never affects baked bytes or the bake record.
    #[serde(default)]
    pub origin: crate::origin::OriginField,
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelDecl {
    /// Source `.gltf`/`.glb` (or a `.prim.ron` placeholder), relative to
    /// `assets/shared/` (or an override).
    pub file: String,
    /// Animation clip sampling rate (frames per second). Default 15.
    #[serde(default)]
    pub anim_fps: Option<f32>,
    /// Clip names that play once and hold the last frame (default: loop).
    #[serde(default)]
    pub once: Vec<String>,
    /// Textured model: a sprite logical path (`sprites/brick`) baked as the
    /// default texture; UVs are kept (glTF `TEXCOORD_0`, generated for fake
    /// objects). Without it textures are sampled into vertex colors.
    #[serde(default)]
    pub texture: Option<String>,
    /// `"rigid"` (default: each vertex follows its heaviest joint — the
    /// N64-era look, cheapest), `"smooth"` (two-joint blend per vertex;
    /// costs a second transform per skinned vertex) or `"smooth4"` (up to
    /// four weights per vertex, TMDL `SKW4`, issue #178: the PC and the Web
    /// bake all four, the N64 and the 3DS bake the two strongest, their
    /// `"smooth"`).
    #[serde(default)]
    pub skinning: Option<String>,
    /// Bake only for these platforms (`["pc"]`: a model too big for a
    /// console's RAM). Default: every platform. A game draws only what
    /// the running platform has (`draw_model` of a missing model draws
    /// nothing). A console's expanded tier is a key of its own
    /// (`n64_expanded`, `n3ds_new`): such a model is in the console's ROM
    /// or app but loaded only on that hardware (ADR 0020); naming the
    /// console covers its tier too.
    #[serde(default)]
    pub platforms: Option<Vec<String>>,
    /// Bake ambient occlusion into the vertex colors (`ao = true`, or
    /// `ao = { strength = 0.8, distance = 0.5, rays = 64, ground = true }`):
    /// how the consoles get AO, at no run-time cost (`crate::ao`).
    #[serde(default)]
    pub ao: Option<crate::ao::AoDecl>,
    /// The asset groups it is in (`crate::groups`); default `["boot"]`.
    #[serde(default)]
    pub groups: Vec<String>,
    /// A LUT (`luts/<name>`) the consoles' bake grades its vertex colors
    /// through (issue #64): the console's color grading, at no run-time
    /// cost. The PC and the Web bake it ungraded (their post stack grades
    /// the frame) plus a graded twin the PC's console profiles draw.
    #[serde(default)]
    pub grading: Option<String>,
    /// Clips whose root motion the bake extracts into a track (issue #65):
    /// the clip plays in place and the game moves the entity by it.
    #[serde(default)]
    pub root_motion: Vec<String>,
    /// Timeline events per clip: `events = { walk = [{ at = 0.25, name =
    /// "foot_l" }, { at = 0.75, name = "sfx:step" }] }` (seconds; `sfx:x`
    /// carries the sound `sounds/x`).
    #[serde(default)]
    pub events: BTreeMap<String, Vec<EventDecl>>,
    /// Compress the clips (TMDL `ANMC`, issue #65): `true` (0.5°, 2 mm,
    /// 0.001 of scale) or `{ rotation = 0.5, translation = 0.002, scale =
    /// 0.001 }`. Less RAM; every frame within the bounds.
    #[serde(default)]
    pub anim_compression: Option<crate::anim_compress::CompressionDecl>,
    /// Its collision mesh (issue #66): a master path (`models/x_col.glb`, a
    /// simplified mesh), `"visual"` (the visual mesh itself) or
    /// `"auto-hull"` (its convex hull). Bakes `collision/<name>` (`TCOL`)
    /// on every target; a scene collider `Mesh("models/<name>")` uses it.
    #[serde(default)]
    pub collision: Option<String>,
    /// Foot IK chains (TMDL `IKCH`, issue #65): `ik = { pelvis = "hips",
    /// left = ["thigh_l", "shin_l", "foot_l"], right = [...] }` by joint
    /// (glTF node) name.
    #[serde(default)]
    pub ik: Option<crate::model::IkDecl>,
    /// Helper joint rules (TMDL `HLPR`, issue #396, ADR 0114): keyed by helper
    /// joint name (`twist` or `bend`). Baked for the PC and the Web only.
    #[serde(default)]
    pub helpers: BTreeMap<String, crate::model::HelperDecl>,
    /// Apply ready-made helper rules for standard VRM 1.0 humanoid helper
    /// joints present in the skeleton (`twist_forearm_l/r`, `twist_upperarm_l/r`,
    /// `help_elbow_l/r`, `help_knee_l/r`, `help_wrist_l/r`, `help_shoulder_l/r`).
    /// Explicit rules in [`helpers`](Self::helpers) override them.
    #[serde(default)]
    pub humanoid_helpers: bool,
    /// Spring chains by name (TMDL `SPRG`, issue #399, ADR 0114): hair,
    /// coats, tails. Baked for every target but the N64; a console moves the
    /// first ones by name, up to its `Caps::max_spring_chains`.
    #[serde(default)]
    pub springs: BTreeMap<String, crate::springs::SpringDecl>,
    /// Groups of spheres and capsules on the body that
    /// [`springs`](Self::springs) stay out of (their `collide`).
    #[serde(default)]
    pub colliders: BTreeMap<String, Vec<crate::springs::ColliderDecl>>,
    /// Mirror X (`S = diag(-1, 1, 1)`) when baking a right-handed glTF into
    /// Trino's left-handed world (+X right, +Y up, +Z forward, issue #171):
    /// negates positions and normals along X, flips triangle winding, mirrors
    /// inverse-bind matrices (`S·M·S`), joint translations and rotations
    /// (`q' = (x, -y, -z, w)`), and mirrors derived collision meshes. Default
    /// `false` (existing projects stay byte-identical).
    #[serde(default)]
    pub mirror_x: bool,
    /// Keep a glTF's primitives as one index range per **material** (TMDL
    /// `SUBM`, issue #177, ADR 0059) instead of merging them: a draw then
    /// makes one batch per range, each with its own texture, material and
    /// bounds. Default `false`: a model with several materials still bakes
    /// as one mesh, byte for byte as before. At most 8 materials; a model
    /// that uses one gets no section.
    #[serde(default)]
    pub submeshes: bool,
    /// With `submeshes`: a baked texture per material, by the glTF
    /// material's name or `#<index>` (`#default` for primitives without a
    /// material): `textures = { wall = "sprites/wall", "#1" = "sprites/floor" }`.
    /// UVs are kept (glTF `TEXCOORD_0`); a material left out draws with
    /// the model's `texture`, else its vertex colors. A scene's
    /// `materials` list can still replace any of them per entity.
    #[serde(default)]
    pub textures: BTreeMap<String, String>,
    /// The data maps of a glTF's materials (issue #365, ADR 0121), by the same
    /// names as `textures`:
    /// `maps = { wall = { normal = "sprites/wall_n", orm = "sprites/wall_orm" } }`.
    /// A scene's entity that gives the model no material draws each submesh
    /// with them, on the PC and the Web; a material file says its own. UVs are
    /// kept. Without `submeshes` the model is one surface: give one entry.
    #[serde(default)]
    pub maps: BTreeMap<String, ModelMaps>,
    /// Bake a box per joint (TMDL `JBND`, issue #180): the vertices each
    /// joint owns, in its own space, for hit tests against a part
    /// (`Renderer::joint_bounds`). Default `false` (a model without it bakes
    /// byte for byte as before). The model's glTF empties need no setting:
    /// they bake as markers (`MRKR`) whenever the file has any.
    #[serde(default)]
    pub joint_bounds: bool,
    /// Deformation check settings (`cargo xtask model bend`, issue #393):
    /// part pairs, optional ROM file, and limit overrides with a mandatory
    /// `reason`. Never read by the model bake (changes zero baked bytes and
    /// keeps the bake record via constant `Debug` output).
    #[serde(default)]
    pub bend: crate::bend::InspectBend,
    /// A strip along the sharp edges, cut and moved by a material's height
    /// (`crate::relief`, issue #368): none on a console unless asked.
    #[serde(default)]
    pub relief_edges: Option<crate::relief::ReliefEdgesDecl>,
    /// `relief_edges`' material, read with the manifest.
    #[serde(skip)]
    pub relief_source: Option<crate::relief::ReliefSource>,
    /// Where this model came from (`crate::origin`, issue #403). Read by tools
    /// only: never affects baked bytes or the bake record.
    #[serde(default)]
    pub origin: crate::origin::OriginField,
    /// Inspect-only topology profile and exceptions (issue #392):
    /// `topology = { profile = "rigid", allow = ["open-borders"], reason = "..." }`.
    /// Read only by `model inspect`; never changes baked bytes or the bake
    /// record (`InspectTopology` has constant `Debug` output).
    #[serde(default)]
    pub topology: crate::topology::InspectTopology,
    /// Store welded smooth normals (averaged across coincident positions) in
    /// the PC/Web `TOON` section for inverted-hull outlines (issue #400, ADR
    /// 0115). Default `false`; console bakes never write `TOON`.
    #[serde(default)]
    pub outline_normals: bool,
    /// Optional baked inverted-hull outline shell for console targets (N64 and
    /// 3DS, issue #400): `{ width_cm = 0.8, color = [r, g, b] }`. Appends a
    /// reversed-winding shell pushed along welded smooth normals as ordinary
    /// triangles (rigid joints kept); ignored on PC and Web.
    #[serde(default)]
    pub outline_hull: Option<crate::model::OutlineHullDecl>,
    /// A surface palette (`surfaces/<name>`, issue #367): each vertex names
    /// one of its entries (`_ENTRY`, or `COLOR_1` with `surf = "color1"`),
    /// baked into the PC's and the Web's `SURF`. The consoles get each
    /// entry's mean color in the vertex colors and its tint group in `SLOT`.
    #[serde(default)]
    pub palette: Option<String>,
    /// `"color1"`: read entry, dirt and occlusion from the glTF's second
    /// color set (red occlusion, green entry, blue dirt) when it has no
    /// `_ENTRY`. Needs `palette`.
    #[serde(default)]
    pub surf: Option<String>,
    /// Levels of detail the bake makes (issue #376, ADR 0132): `lods = {
    /// levels = 3, error = [0.004, 0.012, 0.04], lock = "borders" }`, the
    /// most each may differ from this mesh, in metres. They bake as
    /// `models/<name>.lod1` and on; a scene's `lod: Auto` draws them.
    #[serde(default)]
    pub lods: Option<crate::simplify::LodGenDecl>,
    /// This entry is one of those levels ([`crate::simplify::expand`]); never
    /// in a file.
    #[serde(skip)]
    pub generated: Option<crate::simplify::GeneratedLod>,
    /// Its own texel density target in px/m (issue #363): a number or a
    /// table by platform; what it doesn't name takes `[art] texel_density`.
    /// Read by tools only.
    #[serde(default)]
    pub texel_density: crate::texel::TexelOverride,
}

/// One timeline event of a clip (`[models.*] events`).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct EventDecl {
    /// Seconds into the clip.
    pub at: f32,
    pub name: String,
}

/// One glTF material's data maps in `[models.<name>.maps]` (issue #365).
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelMaps {
    /// A sprite of `kind = "normal"` (the glTF's `normalTexture`).
    #[serde(default)]
    pub normal: Option<String>,
    /// A sprite of `kind = "orm"`: the glTF's `occlusionTexture` and
    /// `metallicRoughnessTexture` in one (`cargo xtask texture pack-orm`).
    #[serde(default)]
    pub orm: Option<String>,
}

impl ModelMaps {
    /// Each map there is: its field, the kind it has to be, its sprite.
    pub fn each(&self) -> impl Iterator<Item = (&'static str, TexKind, &str)> {
        [
            self.normal
                .as_deref()
                .map(|s| ("normal", TexKind::Normal, s)),
            self.orm.as_deref().map(|s| ("orm", TexKind::Orm, s)),
        ]
        .into_iter()
        .flatten()
    }

    /// What a draw shades with.
    pub fn surface(&self) -> trino_core::Surface {
        let id = |s: &Option<String>| match s {
            Some(s) => trino_core::SpriteId::from_path(s),
            None => trino_core::surface_set::NO_MAP,
        };
        trino_core::Surface::of(trino_core::SurfaceMaps::new(
            id(&self.normal),
            id(&self.orm),
        ))
    }
}

impl ModelDecl {
    /// Is this model baked for `target` (a platform or a hardware tier)? A
    /// list naming the PC bakes for the Web too (a PC-class model is a Web
    /// model unless the list says `web` itself), one naming a console for
    /// its expanded tier too; `n64_expanded` alone is that tier only.
    pub fn bakes_for(&self, target: impl Into<trino_scene::Target>) -> bool {
        let target = target.into();
        self.platforms.as_ref().is_none_or(|ps| {
            let named = |t: trino_scene::Target| {
                ps.iter().any(|p| trino_scene::Target::parse(p) == Some(t))
            };
            named(target) || target.fallback().is_some_and(named)
        })
    }

    /// [`options`](Self::options) for a bake on `platform`: its skeleton
    /// budget (joints and weights per vertex, [`trino_core::Caps`]) and the
    /// model's logical name `models/<name>` for the messages. A console's
    /// bake of a skeleton past 32 joints fails here.
    pub fn options_for(&self, platform: Platform, name: &str) -> crate::model::ModelOptions {
        let mut opts = self.options();
        opts.budget = crate::model::SkinBudget::of(platform).for_model(&format!("models/{name}"));
        let pc_web = matches!(platform, Platform::Pc | Platform::Web);
        opts.write_toon = pc_web;
        opts.keep_uvs &= pc_web;
        opts.outline_normals = self.outline_normals && pc_web;
        opts.outline_hull = self.outline_hull.filter(|_| !pc_web);
        opts.bake_helpers = matches!(platform, Platform::Pc | Platform::Web);
        opts.bake_springs = platform != Platform::N64;
        opts.relief = self.relief_on(platform);
        opts
    }

    /// The relief strip of a bake on `platform` (`relief_edges`).
    pub(crate) fn relief_on(&self, platform: Platform) -> Option<crate::relief::ReliefBake> {
        let decl = self.relief_edges.as_ref()?;
        crate::relief::ReliefBake::new(decl, self.relief_source.as_ref(), platform)
    }

    pub fn options(&self) -> crate::model::ModelOptions {
        let mut opts = crate::model::ModelOptions::default();
        if let Some(fps) = self.anim_fps {
            opts.anim_fps = fps;
        }
        opts.once = self.once.clone();
        opts.texture = self.texture.clone();
        opts.simplify = self.generated.as_ref().map(|g| g.options());
        opts.smooth = matches!(self.skinning.as_deref(), Some("smooth" | "smooth4"));
        opts.weights = if self.skinning.as_deref() == Some("smooth4") {
            4
        } else {
            2
        };
        opts.ao = self.ao.as_ref().and_then(|a| a.bake());
        opts.root_motion = self.root_motion.clone();
        opts.anim_compression = self.anim_compression.and_then(|c| c.bounds());
        opts.ik = self.ik.clone();
        opts.helpers = self.helpers.clone();
        opts.humanoid_helpers = self.humanoid_helpers;
        opts.springs = self.springs.clone();
        opts.colliders = self.colliders.clone();
        opts.mirror_x = self.mirror_x;
        opts.submeshes = self.submeshes;
        opts.textures = self.textures.clone();
        opts.keep_uvs = !self.maps.is_empty();
        opts.relief = self.relief_on(Platform::Pc);
        opts.joint_bounds = self.joint_bounds;
        opts.outline_normals = self.outline_normals;
        opts.events = self
            .events
            .iter()
            .map(|(clip, list)| {
                (
                    clip.clone(),
                    list.iter().map(|e| (e.at, e.name.clone())).collect(),
                )
            })
            .collect();
        opts
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpriteDecl {
    /// Source file, relative to `assets/shared/` (or a platform override).
    pub file: String,
    /// Per-platform texture format, e.g. `{ n64 = "CI4", 3ds = "auto" }`.
    #[serde(default)]
    pub formats: BTreeMap<String, String>,
    /// `auto`'s quality preset: `low` (30 dB), `normal` (35, the default)
    /// or `high` (40).
    #[serde(default)]
    pub quality: Option<String>,
    /// The least PSNR (dB) against the master: `auto` keeps it, and a
    /// declared format below it fails the bake.
    #[serde(default)]
    pub min_psnr: Option<f64>,
    /// The asset groups it is in (`crate::groups`); default `["boot"]`.
    #[serde(default)]
    pub groups: Vec<String>,
    /// A sprite (`sprites/x`) drawn with this one while the player's
    /// color-vision mode is on (issue #60): a pattern or a shape, the second
    /// channel for its color. Baked into `access/data`
    /// (`AccessData::icon`).
    #[serde(default)]
    pub cvd_icon: Option<String>,
    /// A LUT (`luts/<name>`) the consoles' bake grades its pixels through
    /// (issue #64), like a model's `grading`.
    #[serde(default)]
    pub grading: Option<String>,
    /// Give the PC and the Web a mipmap chain (Bongo-Kart #178,
    /// `trino_core::mip`): a texture that tiles a floor, a sea or a wall
    /// seen from far stops shimmering. Both sides must be powers of two
    /// (the bake fails otherwise); +33 % of its memory. The consoles ignore
    /// it. Left out: `false` for a color, `true` for a data map (`kind`),
    /// which always has its chain.
    #[serde(default)]
    pub mipmaps: Option<bool>,
    /// What the chain's alpha means (`trino_core::mip::MipAlpha`):
    /// `"opacity"` (the default) weighs each color by it, `"data"` takes
    /// the plain mean, for a texture whose alpha is a height, a gloss or a
    /// mask on an opaque surface. Needs `mipmaps = true`.
    #[serde(default)]
    pub mip_alpha: Option<String>,
    /// Only feeds surface palettes (issue #367): not baked as a sprite on
    /// any platform, so its pixels don't take memory twice and a large
    /// master never reaches a console.
    #[serde(default)]
    pub palette_only: bool,
    /// What its texels are (issue #365, `crate::texture::TexKind`):
    /// `"color"` (the default), or a map a surface is shaded by: `"normal"`,
    /// `"orm"` (occlusion, roughness, metal), `"height"`, `"mask"`, `"nrh"` (a
    /// painted layer's normal, roughness and height in one). A map is
    /// linear, has its chain, and bakes for the PC and the Web only.
    #[serde(default)]
    pub kind: Option<String>,
    /// The mean angle in degrees a normal map may lose in its format, in
    /// place of its `quality`'s (low 2, normal 1, high 0.5); one texel in a
    /// hundred may lose four times as much.
    #[serde(default)]
    pub max_angle: Option<f64>,
    /// A normal map made for DirectX (its green points down): turn it into
    /// glTF's on the way in.
    #[serde(default)]
    pub flip_green: bool,
    /// Paint the light of a normal map into this color on the consoles,
    /// which have none (issue #365).
    #[serde(default)]
    pub bake_light: Option<BakeLight>,
    /// Where this sprite came from (`crate::origin`, issue #403). Read by
    /// tools only: never affects baked bytes or the bake record.
    #[serde(default)]
    pub origin: crate::origin::OriginField,
}

/// A fixed light painted into a color on the consoles, from the maps the PC
/// and the Web shade by: `bake_light = { normal = "sprites/brick_n", orm =
/// "sprites/brick_orm", dir = [0.4, 0.6, 0.7], ambient = 0.5 }`. Each texel is
/// multiplied by `occlusion * (ambient + (1 - ambient) * max(n . dir, 0))`,
/// scaled so that a flat, open texel keeps its color.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BakeLight {
    /// A `kind = "normal"` sprite of the manifest.
    #[serde(default)]
    pub normal: Option<String>,
    /// A `kind = "orm"` sprite: its occlusion.
    #[serde(default)]
    pub orm: Option<String>,
    /// Toward the light, in the texture's own space: +X right, +Y up the
    /// picture, +Z out of the surface.
    #[serde(default = "BakeLight::default_dir")]
    pub dir: [f32; 3],
    /// The share of light that comes from everywhere, 0..=1.
    #[serde(default = "BakeLight::default_ambient")]
    pub ambient: f32,
}

impl BakeLight {
    fn default_dir() -> [f32; 3] {
        [0.4, 0.5, 0.77]
    }

    fn default_ambient() -> f32 {
        0.5
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoundDecl {
    pub file: String,
    /// Bake loop metadata — needed on the N64, where the loop lives in the
    /// wav64. Sounds default to `false` (set it for looping voices: ambient
    /// sources, engines); music defaults to `true` (set `false` for
    /// stingers, which play once).
    #[serde(default, rename = "loop")]
    pub looped: Option<bool>,
    /// Play from storage instead of loading whole (#53). Music defaults to
    /// `true`, sounds to `false`.
    #[serde(default)]
    pub stream: Option<bool>,
    /// `"auto"` (the default: N64 VADPCM, 3DS DSP-ADPCM, PC and Web
    /// Vorbis), one codec for every platform, or a table
    /// `{ n64 = "opus", 3ds = "pcm" }` (platforms left out take `auto`;
    /// the Web takes the PC's). `crate::audio::Codec` lists them.
    #[serde(default)]
    pub codec: Option<PerPlatform<String>>,
    /// Lossy codecs only (Vorbis): 0..=10, like `oggenc -q`. Default 5.
    #[serde(default)]
    pub quality: Option<f32>,
    /// Resample the master per platform: `22050`, or
    /// `{ n64 = 22050, 3ds = 32728 }` (left out = the master's rate).
    #[serde(default)]
    pub sample_rate: Option<PerPlatform<u32>>,
    /// `true`: a stereo `[music.*]` master bakes as its average on the PC and
    /// the Web too, about half the size (ADR 0074). Default `false`: it keeps its
    /// two channels there. Sounds and the consoles are mono whatever it says.
    #[serde(default)]
    pub mono: Option<bool>,
    /// The mixer bus it plays on by default (`trino_core::Bus` labels:
    /// music, sfx, voice, ambience, ui). Default: `sfx` for sounds, `music`
    /// for music.
    #[serde(default)]
    pub bus: Option<String>,
    /// The asset groups it is in (`crate::groups`); default `["boot"]`.
    #[serde(default)]
    pub groups: Vec<String>,
    /// A string-table key (`cap.whistle`) shown as a caption while it
    /// plays, when the player's caption mode wants it (issue #60). Every
    /// language should have it (`cargo xtask access check`).
    #[serde(default)]
    pub caption: Option<String>,
    /// Shown in the `important` caption mode, and must have a caption: a
    /// whistle, an alarm, a line the game depends on.
    #[serde(default)]
    pub important: Option<bool>,
    /// 0..=255: a full caption queue drops the lowest first. Default 0
    /// (100 when `important`).
    #[serde(default)]
    pub caption_priority: Option<u8>,
    /// The caption points at the sound (an arrow from its pan).
    #[serde(default)]
    pub direction: Option<bool>,
    /// How long the caption stays, seconds (default 3).
    #[serde(default)]
    pub caption_seconds: Option<f32>,
    /// Where this audio asset came from (`crate::origin`, issue #403). Read by
    /// tools only: never affects baked bytes or the bake record.
    #[serde(default)]
    pub origin: crate::origin::OriginField,
}

/// One value for every platform, or a table by platform key (`pc`, `n64`,
/// `3ds`, `web`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum PerPlatform<T> {
    All(T),
    Each(BTreeMap<String, T>),
}

impl<T: Clone> PerPlatform<T> {
    /// The value for `platform`: its own key (`3ds` or `n3ds`), else the
    /// fallback platform's (the PC's for the Web), else `None`.
    pub fn get(&self, platform: Platform) -> Option<T> {
        match self {
            PerPlatform::All(v) => Some(v.clone()),
            PerPlatform::Each(map) => {
                let of = |p: Platform| {
                    map.iter()
                        .find(|(k, _)| Platform::parse(k) == Some(p))
                        .map(|(_, v)| v.clone())
                };
                of(platform).or_else(|| platform.fallback().and_then(of))
            }
        }
    }

    /// Keys that name no platform.
    pub fn unknown_keys(&self) -> Vec<String> {
        match self {
            PerPlatform::All(_) => Vec::new(),
            PerPlatform::Each(map) => map
                .keys()
                .filter(|k| Platform::parse(k).is_none())
                .cloned()
                .collect(),
        }
    }
}

impl SoundDecl {
    /// Loop flag of a `[sounds.*]` entry.
    pub fn sound_loops(&self) -> bool {
        self.looped.unwrap_or(false)
    }

    /// Loop flag of a `[music.*]` entry.
    pub fn music_loops(&self) -> bool {
        self.looped.unwrap_or(true)
    }

    /// The bake settings of this sound (`music` = a `[music.*]` entry) for
    /// `platform`; errors name the key and the accepted values.
    pub fn audio_settings(
        &self,
        music: bool,
        platform: Platform,
    ) -> Result<crate::audio::AudioSettings, String> {
        crate::audio::AudioSettings::from_decl(self, music, platform)
    }
}

impl Manifest {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Self::parse(path, &text)
    }

    /// [`load`](Self::load) of a `text` that is to be the manifest at `path`:
    /// what it names is looked for beside it.
    pub fn parse(path: &Path, text: &str) -> Result<Self, String> {
        let mut manifest: Manifest =
            toml::from_str(text).map_err(|e| format!("{}: {e}", path.display()))?;
        crate::origin::validate_parsed(&manifest, path)?;
        manifest
            .check_art()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        crate::i18n::resolve(&mut manifest, path.parent().unwrap_or(Path::new("")))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        crate::simplify::expand(&mut manifest).map_err(|e| format!("{}: {e}", path.display()))?;
        manifest
            .read_reliefs(path.parent().unwrap_or(Path::new("")))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if manifest.version != 1 {
            return Err(format!(
                "{}: unsupported manifest version {} (expected 1)",
                path.display(),
                manifest.version
            ));
        }
        let textures = manifest
            .sprites
            .iter()
            .map(|(n, d)| (format!("sprites/{n}"), d.quality.as_deref(), d.min_psnr))
            .chain(
                manifest
                    .fonts
                    .iter()
                    .map(|(n, d)| (format!("fonts/{n}"), d.quality.as_deref(), d.min_psnr)),
            );
        for (logical, quality, min_psnr) in textures {
            if let Some(q) = quality
                && crate::texture::Quality::parse(q).is_none()
            {
                return Err(format!(
                    "{}: `{logical}`: quality `{q}` (low, normal, high)",
                    path.display()
                ));
            }
            if let Some(v) = min_psnr
                && !(v.is_finite() && v >= 0.0)
            {
                return Err(format!(
                    "{}: `{logical}`: min_psnr {v} (a number of dB, 0 or more)",
                    path.display()
                ));
            }
        }
        for (name, decl) in &manifest.sprites {
            decl.check_mip_alpha()
                .and_then(|()| decl.check_kind())
                .and_then(|()| manifest.check_bake_light(decl))
                .map_err(|e| format!("{}: `sprites/{name}`: {e}", path.display()))?;
        }
        let audio = [
            ("sounds", false, &manifest.sounds),
            ("music", true, &manifest.music),
        ];
        for (prefix, music, section) in audio {
            for (name, decl) in section {
                for platform in Platform::ALL {
                    decl.audio_settings(music, platform)
                        .map_err(|e| format!("{}: `{prefix}/{name}`: {e}", path.display()))?;
                }
                if let Some(s) = decl.caption_seconds
                    && !(s.is_finite() && s > 0.0 && s <= 60.0)
                {
                    return Err(format!(
                        "{}: `{prefix}/{name}`: caption_seconds {s} (more than 0, at most 60)",
                        path.display()
                    ));
                }
                if decl.caption.as_deref().is_some_and(str::is_empty) {
                    return Err(format!(
                        "{}: `{prefix}/{name}`: caption is empty (a string-table key)",
                        path.display()
                    ));
                }
            }
        }
        for (name, decl) in &manifest.sprites {
            if let Some(icon) = &decl.cvd_icon {
                let known = icon
                    .strip_prefix("sprites/")
                    .is_some_and(|n| manifest.sprites.contains_key(n));
                if !known {
                    return Err(format!(
                        "{}: `sprites/{name}`: cvd_icon `{icon}` is not a sprite of the manifest \
                         (`sprites/<name>`)",
                        path.display()
                    ));
                }
            }
        }
        let mut rust = std::collections::BTreeMap::new();
        for (name, decl) in &manifest.tuning {
            decl.check(name)
                .map_err(|e| format!("{}: `tuning/{name}`: {e}", path.display()))?;
            // As paths: `a//b.rs` is `a/b.rs`.
            if let Some(other) = rust.insert(Path::new(&decl.rust), name) {
                return Err(format!(
                    "{}: `tuning/{other}` and `tuning/{name}` have the same rust `{}`: each \
                     table is written to a file of its own",
                    path.display(),
                    decl.rust
                ));
            }
        }
        manifest
            .check_grading()
            .and_then(|_| manifest.check_palettes())
            .and_then(|_| manifest.check_blob_key())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        manifest
            .check_groups()
            .and_then(|_| manifest.check_memory())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        for (name, m) in &manifest.models {
            if let Some(bend) = m.bend.as_ref() {
                bend.validate()
                    .map_err(|e| format!("{}: model `{name}`: bend: {e}", path.display()))?;
            }
            if let Some(k) = m.skinning.as_deref()
                && !matches!(k, "rigid" | "smooth" | "smooth4")
            {
                return Err(format!(
                    "{}: model `{name}`: unknown skinning `{k}` (rigid, smooth, smooth4)",
                    path.display()
                ));
            }
            for p in m.platforms.iter().flatten() {
                if trino_scene::Target::parse(p).is_none() {
                    return Err(format!(
                        "{}: model `{name}`: unknown platform `{p}` \
                         (pc, n64, 3ds, web, n64_expanded, n3ds_new)",
                        path.display()
                    ));
                }
            }
            if !m.textures.is_empty() && !m.submeshes {
                return Err(format!(
                    "{}: model `{name}`: `textures` is per material, so it needs \
                     `submeshes = true` (one texture for the whole model is `texture`)",
                    path.display()
                ));
            }
            for (material, sprite) in &m.textures {
                let known = sprite
                    .strip_prefix("sprites/")
                    .is_some_and(|n| manifest.sprites.contains_key(n));
                if !known {
                    return Err(format!(
                        "{}: model `{name}`: textures `{material}` = `{sprite}` is not a \
                         sprite of the manifest (`sprites/<name>`)",
                        path.display()
                    ));
                }
            }
            if m.maps.len() > 1 && !m.submeshes {
                return Err(format!(
                    "{}: model `{name}`: `maps` names {} materials, so it needs \
                     `submeshes = true` (without it the model is one surface)",
                    path.display(),
                    m.maps.len()
                ));
            }
            for (material, maps) in &m.maps {
                for (field, wants, sprite) in maps.each() {
                    let problem = match sprite
                        .strip_prefix("sprites/")
                        .and_then(|n| manifest.sprites.get(n))
                    {
                        None => "is not a sprite of the manifest (`sprites/<name>`)".to_string(),
                        Some(s) if s.tex_kind() != wants => format!(
                            "is {} there: set `kind = \"{}\"` on [sprites.{}]",
                            s.tex_kind().name(),
                            wants.name(),
                            &sprite["sprites/".len()..]
                        ),
                        Some(_) => continue,
                    };
                    return Err(format!(
                        "{}: model `{name}`: maps `{material}`: {field} = `{sprite}` {problem}",
                        path.display()
                    ));
                }
            }
            m.topology
                .config(name)
                .map_err(|e| format!("{}: {e}", path.display()))?;
        }
        if let Some(profile) = crate::profile::selected() {
            profile.apply(&mut manifest, path.parent().unwrap_or(Path::new("")))?;
        }
        Ok(manifest)
    }
}

impl Manifest {
    /// Models name declared palettes, and a `palette_only` sprite is named
    /// by nothing that draws it.
    /// Is `logical` (`sprites/<name>`) declared `palette_only`: baked only
    /// into its palette, so nothing else can draw it.
    pub fn is_palette_only(&self, logical: &str) -> bool {
        logical
            .strip_prefix("sprites/")
            .is_some_and(|n| self.sprites.get(n).is_some_and(|d| d.palette_only))
    }

    /// Can a host of `platform` (the PC or the Web) draw the palette
    /// `logical`, so that its arrays are baked there? Not when models name it
    /// and `platforms` leaves every one of them out: a palette of console
    /// props costs the PC no texture and no pipeline. One no model names yet
    /// is baked, so that it can be looked at while it is written.
    pub fn palette_bakes_for(&self, logical: &str, platform: Platform) -> bool {
        let models = self.models.values();
        let mut named = models.filter(|m| m.palette.as_deref() == Some(logical));
        match named.next() {
            None => true,
            Some(first) => first.bakes_for(platform) || named.any(|m| m.bakes_for(platform)),
        }
    }

    fn check_palettes(&self) -> Result<(), String> {
        for name in self.palettes.keys() {
            if name.is_empty() || name.contains('/') {
                return Err(format!(
                    "`palettes.{name}`: a palette's name has no `/` and is not empty"
                ));
            }
        }
        let only = |sprite: &str| self.is_palette_only(sprite);
        for (name, m) in &self.models {
            if let Some(p) = &m.palette
                && !p
                    .strip_prefix("surfaces/")
                    .is_some_and(|n| self.palettes.contains_key(n))
            {
                return Err(format!(
                    "`models/{name}`: palette `{p}` is not a palette of the manifest \
                     (`surfaces/<name>`)"
                ));
            }
            if let Some(s) = &m.surf {
                if s != "color1" {
                    return Err(format!("`models/{name}`: surf `{s}` (only `color1`)"));
                }
                if m.palette.is_none() {
                    return Err(format!("`models/{name}`: surf needs `palette`"));
                }
            }
            // Toon shading needs the vertex stream the surfaces take.
            if m.palette.is_some() && (m.outline_normals || m.outline_hull.is_some()) {
                return Err(format!(
                    "`models/{name}`: a palette model has no outline (`outline_normals`, \
                     `outline_hull`)"
                ));
            }
            if m.palette.is_some() && !m.textures.is_empty() {
                return Err(format!(
                    "`models/{name}`: a palette model draws one base texture (`texture`), not \
                     `textures` per material"
                ));
            }
            if let Some(s) = m
                .texture
                .iter()
                .chain(m.textures.values())
                .find(|s| only(s))
            {
                return Err(format!(
                    "`models/{name}`: `{s}` is `palette_only`: it is not baked as a sprite"
                ));
            }
        }
        for (name, d) in &self.sprites {
            if let Some(icon) = &d.cvd_icon
                && only(icon)
            {
                return Err(format!(
                    "`sprites/{name}`: cvd_icon `{icon}` is `palette_only`: it is not baked as \
                     a sprite"
                ));
            }
            if d.palette_only && (d.cvd_icon.is_some() || !d.groups.is_empty()) {
                return Err(format!(
                    "`sprites/{name}`: a `palette_only` sprite has no `groups` and no `cvd_icon`: \
                     nothing draws it"
                ));
            }
        }
        Ok(())
    }

    /// `blob = false` is a scene's key.
    fn check_blob_key(&self) -> Result<(), String> {
        for (section, decls) in [
            ("blobs", &self.blobs),
            ("particles", &self.particles),
            ("luts", &self.luts),
        ] {
            if let Some((name, _)) = decls.iter().find(|(_, d)| !d.blob) {
                return Err(format!(
                    "[{section}.{name}]: `blob = false` is for [scenes.*] only"
                ));
            }
        }
        Ok(())
    }

    /// Every `grading` names a declared LUT; `bake_grading` is on scenes
    /// only.
    fn check_grading(&self) -> Result<(), String> {
        let named = self
            .models
            .iter()
            .map(|(n, d)| (format!("models/{n}"), &d.grading))
            .chain(
                self.sprites
                    .iter()
                    .map(|(n, d)| (format!("sprites/{n}"), &d.grading)),
            );
        for (logical, grading) in named {
            if let Some(g) = grading
                && !g
                    .strip_prefix("luts/")
                    .is_some_and(|n| self.luts.contains_key(n))
            {
                return Err(format!(
                    "`{logical}`: grading `{g}` is not a LUT of the manifest (`luts/<name>`)"
                ));
            }
        }
        let others = [
            ("blobs", &self.blobs),
            ("particles", &self.particles),
            ("luts", &self.luts),
        ];
        for (section, map) in others {
            if let Some(name) = map.iter().find(|(_, d)| d.bake_grading).map(|(n, _)| n) {
                return Err(format!(
                    "`{section}/{name}`: bake_grading is a `[scenes.*]` option"
                ));
            }
        }
        Ok(())
    }

    /// The `TLUT` blob of the LUT `logical` (`luts/<name>`), from its master
    /// as `platform` resolves it.
    pub fn lut_blob(
        &self,
        assets_root: &Path,
        platform: Platform,
        logical: &str,
    ) -> Result<Vec<u8>, String> {
        let decl = logical
            .strip_prefix("luts/")
            .and_then(|n| self.luts.get(n))
            .ok_or_else(|| format!("`{logical}` is not a LUT of the manifest"))?;
        let source = crate::resolve_source(assets_root, platform, &decl.file)?;
        crate::lut::bake(&source).map_err(|e| format!("`{logical}`: {e}"))
    }

    /// The LUT a console bake grades `grading` through, or `None` (no
    /// grading, or a platform that grades at run time).
    pub fn console_grading(
        &self,
        assets_root: &Path,
        platform: Platform,
        grading: Option<&str>,
    ) -> Result<Option<Vec<u8>>, String> {
        match grading {
            Some(g) if matches!(platform, Platform::N64 | Platform::N3ds) => {
                self.lut_blob(assets_root, platform, g).map(Some)
            }
            _ => Ok(None),
        }
    }
}

/// A sprite's pixels as a console's bake converts them
/// ([`Manifest::console_color`]).
pub struct ConsoleColor {
    /// The master file it came from.
    pub source: std::path::PathBuf,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// The pixels are not the file's any more (a light or a LUT went in).
    pub painted: bool,
}

impl Manifest {
    /// `decl`'s master for `platform`, a console: the light of its maps
    /// painted in (`bake_light`), then its `grading` LUT (issue #64).
    pub fn console_color(
        &self,
        assets_root: &Path,
        platform: Platform,
        decl: &SpriteDecl,
    ) -> Result<ConsoleColor, String> {
        let source = crate::resolve_source(assets_root, platform, &decl.file)?;
        let (width, height, mut rgba) = decl.decode(&source)?;
        let mut painted = self.paint_light(assets_root, decl, width, height, &mut rgba)?;
        if let Some(blob) = self.console_grading(assets_root, platform, decl.grading.as_deref())? {
            let lut = trino_core::Lut::parse(&blob).map_err(|e| format!("grading: {e:?}"))?;
            crate::lut::grade_rgba(&mut rgba, &lut);
            painted = true;
        }
        Ok(ConsoleColor {
            source,
            width,
            height,
            rgba,
            painted,
        })
    }

    /// Paint `decl`'s `bake_light` into `rgba` (`w` x `h`), from the maps
    /// the PC shades by. `false`: it has none.
    pub(crate) fn paint_light(
        &self,
        assets_root: &Path,
        decl: &SpriteDecl,
        w: u32,
        h: u32,
        rgba: &mut [u8],
    ) -> Result<bool, String> {
        let Some(light) = &decl.bake_light else {
            return Ok(false);
        };
        let map = |named: &Option<String>| {
            let Some(d) = named
                .as_deref()
                .and_then(|n| n.strip_prefix("sprites/"))
                .and_then(|n| self.sprites.get(n))
            else {
                return Ok(None);
            };
            let source = crate::resolve_source(assets_root, Platform::Pc, &d.file)?;
            d.decode(&source).map(Some)
        };
        let (normal, orm) = (map(&light.normal)?, map(&light.orm)?);
        crate::texture::bake_light(
            (w, h, rgba),
            light,
            normal.as_ref().map(|(w, h, px)| (*w, *h, &px[..])),
            orm.as_ref().map(|(w, h, px)| (*w, *h, &px[..])),
        );
        Ok(true)
    }

    /// The sprites `decl`'s `bake_light` reads, as manifest entries.
    pub(crate) fn light_maps<'a>(
        &'a self,
        decl: &'a SpriteDecl,
    ) -> impl Iterator<Item = &'a SpriteDecl> {
        let maps = decl
            .bake_light
            .iter()
            .flat_map(|l| [l.normal.as_deref(), l.orm.as_deref()]);
        maps.flatten()
            .filter_map(|n| self.sprites.get(n.strip_prefix("sprites/")?))
    }

    /// `bake_light` names maps of the right kind, and its light is one.
    fn check_bake_light(&self, decl: &SpriteDecl) -> Result<(), String> {
        let Some(l) = &decl.bake_light else {
            return Ok(());
        };
        if decl.tex_kind().is_data() {
            return Err("bake_light paints into a color, and this is a data map".into());
        }
        if l.normal.is_none() && l.orm.is_none() {
            return Err(
                "bake_light needs the maps it takes the light from: normal = \"sprites/x_n\", \
                 orm = \"sprites/x_orm\", or both"
                    .into(),
            );
        }
        for (key, named, kind) in [
            ("normal", &l.normal, TexKind::Normal),
            ("orm", &l.orm, TexKind::Orm),
        ] {
            let Some(named) = named else { continue };
            let found = named
                .strip_prefix("sprites/")
                .and_then(|n| self.sprites.get(n))
                .map(SpriteDecl::tex_kind);
            if found != Some(kind) {
                return Err(format!(
                    "bake_light: {key} `{named}` is not a `kind = \"{}\"` sprite of the manifest",
                    kind.name()
                ));
            }
        }
        if !l.dir.iter().all(|v| v.is_finite()) || l.dir[2] <= 0.0 {
            return Err(format!(
                "bake_light: dir {:?} (toward the light: +X right, +Y up, +Z out of the surface, \
                 and Z more than 0)",
                l.dir
            ));
        }
        if !(0.0..=1.0).contains(&l.ambient) {
            return Err(format!("bake_light: ambient {} (0 to 1)", l.ambient));
        }
        Ok(())
    }
}

impl SpriteDecl {
    /// What its texels are (validated at load).
    pub fn tex_kind(&self) -> TexKind {
        self.kind
            .as_deref()
            .and_then(TexKind::parse)
            .unwrap_or_default()
    }

    /// The mipmap chain it asks for (validated at load).
    pub fn chain(&self) -> Option<MipAlpha> {
        if let Some(mean) = self.tex_kind().mip() {
            return Some(mean);
        }
        let alpha = self.mip_alpha.as_deref().and_then(MipAlpha::parse);
        self.mipmaps
            .unwrap_or_default()
            .then(|| alpha.unwrap_or_default())
    }

    /// Is it baked for `platform`? A data map is not for a console: it has
    /// no surface maps, and its color carries the light (`bake_light`).
    pub fn bakes_on(&self, platform: Platform) -> bool {
        !self.palette_only
            && (!self.tex_kind().is_data() || matches!(platform, Platform::Pc | Platform::Web))
    }

    /// Its master (`source`, a PNG) as the bake takes it: width, height and
    /// RGBA8, a DirectX normal map's green turned.
    pub fn decode(&self, source: &Path) -> Result<(u32, u32, Vec<u8>), String> {
        let (w, h, mut rgba) = crate::decode_png(source)?;
        if self.flip_green {
            crate::texture::flip_green(&mut rgba);
        }
        Ok((w, h, rgba))
    }

    fn check_kind(&self) -> Result<(), String> {
        if let Some(k) = self.kind.as_deref()
            && TexKind::parse(k).is_none()
        {
            return Err(format!("kind `{k}` ({})", TexKind::names()));
        }
        let kind = self.tex_kind();
        if kind.is_data() {
            let word = kind.name();
            let refused = [
                ("grading", self.grading.is_some()),
                ("cvd_icon", self.cvd_icon.is_some()),
                ("mip_alpha", self.mip_alpha.is_some()),
            ];
            if let Some((key, _)) = refused.iter().find(|(_, set)| *set) {
                return Err(format!(
                    "{key} is a color's, and `kind = \"{word}\"` is a data map"
                ));
            }
            if self.mipmaps == Some(false) {
                return Err(format!(
                    "`kind = \"{word}\"` always has its mipmaps: without them a far surface \
                     sparkles"
                ));
            }
        }
        if !kind.has_normal() {
            for (key, set) in [
                ("flip_green", self.flip_green),
                ("max_angle", self.max_angle.is_some()),
            ] {
                if set {
                    return Err(format!("{key} is a normal map's: add `kind = \"normal\"`"));
                }
            }
        }
        match self.max_angle {
            Some(v) if !(v.is_finite() && v > 0.0 && v <= 45.0) => Err(format!(
                "max_angle {v} (degrees, more than 0 and at most 45)"
            )),
            _ => Ok(()),
        }
    }

    fn check_mip_alpha(&self) -> Result<(), String> {
        match self.mip_alpha.as_deref() {
            Some(a) if MipAlpha::parse(a).is_none() => {
                Err(format!("mip_alpha `{a}` (opacity, data)"))
            }
            Some(_) if !self.mipmaps.unwrap_or_default() && !self.tex_kind().is_data() => {
                Err("mip_alpha says how a mipmap chain is averaged: add `mipmaps = true`".into())
            }
            _ => Ok(()),
        }
    }

    /// What `crate::texture::choose` needs for `platform`.
    pub fn settings(&self, platform: Platform) -> crate::texture::TextureSettings {
        crate::texture::TextureSettings {
            kind: self.tex_kind(),
            max_angle: self.max_angle,
            chain: self
                .chain()
                .filter(|_| matches!(platform, Platform::Pc | Platform::Web)),
            ..texture_settings(
                self.formats.get(platform.key()),
                self.quality.as_deref(),
                self.min_psnr,
            )
        }
    }

    /// The declared format for `platform` (`"auto"` included) or the
    /// platform's default, validating support; `crate::texture::choose`
    /// resolves `auto` from the pixels. Declared-but-unsupported and
    /// undeclared-with-no-default are errors.
    pub fn format_for(&self, logical: &str, platform: Platform) -> Result<String, String> {
        let declared = self.formats.get(platform.key());
        match declared {
            Some(f) => {
                if f == "auto" || platform.supported_texture_formats().contains(&f.as_str()) {
                    Ok(f.clone())
                } else {
                    Err(format!(
                        "sprite `{logical}`: format `{f}` is not supported on {} (supported: auto, {})",
                        platform.key(),
                        platform.supported_texture_formats().join(", ")
                    ))
                }
            }
            None => platform
                .default_texture_format()
                .map(String::from)
                .ok_or_else(|| {
                    format!(
                        "sprite `{logical}`: no format declared for {} and this platform has no \
                     safe default — add `formats = {{ {} = \"auto\" }}` (or CI4/CI8/RGBA5551/\
                     I4/I8) to the manifest",
                        platform.key(),
                        platform.key()
                    )
                }),
        }
    }
}

/// Settings from a sprite's or font's manifest keys (validated at load).
pub(crate) fn texture_settings(
    format: Option<&String>,
    quality: Option<&str>,
    min_psnr: Option<f64>,
) -> crate::texture::TextureSettings {
    crate::texture::TextureSettings {
        format: format.cloned(),
        quality: quality
            .and_then(crate::texture::Quality::parse)
            .unwrap_or_default(),
        min_psnr,
        ..Default::default()
    }
}

/// Text-level manifest edits that keep the file's comments and layout —
/// what the editor (and scripts) use to add or retarget models.
pub mod edit {
    use std::ops::Range;
    use std::path::Path;

    use toml_edit::{Document, Item, Key, Table};

    #[cfg(test)]
    std::thread_local! {
        /// How many times a whole manifest was read: an edit's work is in it.
        static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// The manifest as TOML. Every edit starts here: a file that does not
    /// read is left alone, and said where it stops.
    fn read(text: &str) -> Result<Document<&str>, String> {
        #[cfg(test)]
        READS.set(READS.get() + 1);
        Document::parse(text).map_err(|e| {
            let at = e.span().map_or(0, |s| s.start.min(text.len()));
            format!(
                "the manifest is not valid TOML (line {}): {}; mend it by hand first",
                line_of(text, at) + 1,
                e.message()
            )
        })
    }

    /// The line byte `at` is on, from 0.
    fn line_of(text: &str, at: usize) -> usize {
        text.as_bytes()[..at]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
    }

    /// Append `[models.<name>]` with `file`. Errors if the name exists.
    pub fn add_model(text: &str, name: &str, file: &str) -> Result<String, String> {
        if declares(&read(text)?, "models", name) {
            return Err(format!("model `{name}` already exists in the manifest"));
        }
        let mut out = text.trim_end().to_string();
        out.push_str(&format!("\n\n[models.{name}]\nfile = \"{file}\"\n"));
        Ok(out)
    }

    /// Append `[sprites.<name>]` with `file` and an explicit N64 format
    /// (the N64 has no safe default). Errors if the name exists.
    pub fn add_sprite(text: &str, name: &str, file: &str, n64: &str) -> Result<String, String> {
        if declares(&read(text)?, "sprites", name) {
            return Err(format!("sprite `{name}` already exists in the manifest"));
        }
        let mut out = text.trim_end().to_string();
        out.push_str(&format!(
            "\n\n[sprites.{name}]\nfile = \"{file}\"\nformats = {{ n64 = \"{n64}\" }}\n"
        ));
        Ok(out)
    }

    /// Append `[blobs.<name>]` with `file`. Errors if the name exists.
    pub fn add_blob(text: &str, name: &str, file: &str) -> Result<String, String> {
        if declares(&read(text)?, "blobs", name) {
            return Err(format!("blob `{name}` already exists in the manifest"));
        }
        let mut out = text.trim_end().to_string();
        out.push_str(&format!("\n\n[blobs.{name}]\nfile = \"{file}\"\n"));
        Ok(out)
    }

    /// A valid logical name from a file stem (`My Rock 2` -> `my-rock-2`).
    pub fn name_from_stem(stem: &str) -> String {
        let mut out = String::new();
        for c in stem.chars() {
            if c.is_ascii_alphanumeric() {
                out.push(c.to_ascii_lowercase());
            } else if !out.ends_with('-') && !out.is_empty() {
                out.push('-');
            }
        }
        out.trim_end_matches('-').to_string()
    }

    /// Point `[models.<name>]` at a new `file` (placeholder → real art).
    pub fn set_model_file(text: &str, name: &str, file: &str) -> Result<String, String> {
        let doc = read(text)?;
        let table = header_table(&doc, "models", name)
            .ok_or_else(|| format!("model `{name}` not found in the manifest"))?;
        if entry(table, "file").is_none() {
            return Err(format!("model `{name}` has no `file` line"));
        }
        set_key(text, "models", name, "file", Some(&toml_str(file)))
    }

    /// Set (`Some(value)`, a TOML value such as `{ strength = 0.8 }`) or
    /// remove (`None`) the `ao` key of `[models.<name>]`: baked vertex
    /// ambient occlusion (`crate::ao`). Keeps every other line.
    pub fn set_model_ao(text: &str, name: &str, value: Option<&str>) -> Result<String, String> {
        set_key(text, "models", name, "ao", value)
    }

    /// Set (`Some(value)`, [`ReliefEdgesDecl::to_toml`](crate::relief::ReliefEdgesDecl::to_toml))
    /// or remove (`None`) the `relief_edges` key of `[models.<name>]`: the
    /// strip along its sharp edges (`crate::relief`). Keeps every other line.
    pub fn set_model_relief_edges(
        text: &str,
        name: &str,
        value: Option<&str>,
    ) -> Result<String, String> {
        set_key(text, "models", name, "relief_edges", value)
    }

    /// Set (`Some(value)`, [`LodGenDecl::to_toml`](crate::simplify::LodGenDecl::to_toml))
    /// or remove (`None`) the `lods` key of `[models.<name>]`: the levels of
    /// detail the bake makes (`crate::simplify`). Keeps every other line.
    pub fn set_model_lods(text: &str, name: &str, value: Option<&str>) -> Result<String, String> {
        set_key(text, "models", name, "lods", value)
    }

    /// Set the timeline events of one clip of `[models.<name>]` (issue #65):
    /// its `events.<clip>` line, removed when `events` is empty. Times in
    /// seconds; what the editor's Animation tab writes.
    pub fn set_model_events(
        text: &str,
        name: &str,
        clip: &str,
        events: &[(f32, String)],
    ) -> Result<String, String> {
        // Only the dotted `events.<clip> = [..]` form is edited line by line;
        // an `events = { .. }` inline table or an `[models.<name>.events]`
        // sub-table would get a second, conflicting definition (invalid TOML).
        let doc = read(text)?;
        let table = header_table(&doc, "models", name)
            .ok_or_else(|| format!("model `{name}` not found in the manifest"))?;
        let dotted = |e: &Item| e.as_table().is_some_and(Table::is_dotted);
        if table.get("events").is_some_and(|e| !dotted(e)) {
            let name = toml_key(name);
            return Err(format!(
                "`[models.{name}]` declares its events as a table (`events = {{ .. }}` or \
                 `[models.{name}.events]`): edit them in assets/manifest.toml, or write them \
                 one clip a line (`events.<clip> = [..]`) to edit them here"
            ));
        }
        let key = format!("events.{}", toml_key(clip));
        let value = (!events.is_empty()).then(|| {
            let list: Vec<String> = events
                .iter()
                .map(|(t, n)| format!("{{ at = {}, name = {} }}", toml_f32(*t), toml_str(n)))
                .collect();
            format!("[{}]", list.join(", "))
        });
        set_key(text, "models", name, &key, value.as_deref())
    }

    /// Set the clips of `[models.<name>]` whose root motion the bake
    /// extracts (`root_motion`, removed when empty).
    pub fn set_model_root_motion(
        text: &str,
        name: &str,
        clips: &[String],
    ) -> Result<String, String> {
        let value = (!clips.is_empty()).then(|| {
            let list: Vec<String> = clips.iter().map(|c| toml_str(c)).collect();
            format!("[{}]", list.join(", "))
        });
        set_key(text, "models", name, "root_motion", value.as_deref())
    }

    /// A TOML key, quoted unless bare.
    fn toml_key(k: &str) -> String {
        if !k.is_empty()
            && k.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        {
            k.to_string()
        } else {
            toml_str(k)
        }
    }

    fn toml_str(s: &str) -> String {
        format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    }

    /// Seconds as TOML: always a float, at most 4 decimals.
    fn toml_f32(v: f32) -> String {
        let s = format!("{:.4}", v);
        let s = s.trim_end_matches('0');
        if s.ends_with('.') {
            format!("{s}0")
        } else {
            s.to_string()
        }
    }

    /// Set or remove (`None`) one platform's entry of the `formats` table
    /// of `[sprites.<name>]` or `[fonts.<name>]` (`kind`): `"auto"`, `"ETC1"`,
    /// ... — what the editor's texture inspector writes. An empty table
    /// removes the line. Keeps every other line.
    pub fn set_texture_format(
        text: &str,
        kind: &str,
        name: &str,
        platform: &str,
        format: Option<&str>,
    ) -> Result<String, String> {
        let current = table_value(text, kind, name, "formats")?;
        let mut formats: std::collections::BTreeMap<String, String> = match current {
            Some(v) => toml::from_str::<toml::Table>(&format!("v = {v}"))
                .ok()
                .and_then(|t| t.get("v").cloned())
                .and_then(|v| v.try_into().ok())
                .ok_or_else(|| format!("`[{kind}.{name}]`: `formats` is not a table of strings"))?,
            None => Default::default(),
        };
        match format {
            Some(f) => {
                formats.insert(platform.to_string(), f.to_string());
            }
            None => {
                formats.remove(platform);
            }
        }
        let value = (!formats.is_empty()).then(|| {
            let items: Vec<String> = formats
                .iter()
                .map(|(k, v)| format!("{k} = \"{v}\""))
                .collect();
            format!("{{ {} }}", items.join(", "))
        });
        set_key(text, kind, name, "formats", value.as_deref())
    }

    /// Set or remove a texture's `quality` (`"high"`, written quoted),
    /// `min_psnr` or `max_angle` (numbers), or `flip_green` (`true`).
    pub fn set_texture_key(
        text: &str,
        kind: &str,
        name: &str,
        key: &str,
        value: Option<&str>,
    ) -> Result<String, String> {
        let value = match (key, value) {
            ("quality", Some(q)) => Some(format!("\"{q}\"")),
            ("min_psnr" | "max_angle" | "flip_green", Some(v)) => Some(v.to_string()),
            (_, None) => None,
            (other, _) => {
                return Err(format!(
                    "`{other}` is not a texture key (quality, min_psnr, max_angle, flip_green)"
                ));
            }
        };
        set_key(text, kind, name, key, value.as_deref())
    }

    /// Say what a sprite's texels are (`kind`; a color is the default, left
    /// out), and drop the keys the new kind refuses or reads otherwise: a
    /// format is chosen among its kind's.
    pub fn set_sprite_kind(
        text: &str,
        name: &str,
        kind: crate::texture::TexKind,
    ) -> Result<String, String> {
        let mut drop = vec!["formats", "min_psnr", "mip_alpha", "mipmaps"];
        if kind.is_data() {
            drop.extend(["cvd_icon", "grading", "bake_light"]);
        }
        if !kind.has_normal() {
            drop.extend(["flip_green", "max_angle"]);
        }
        let mut text = text.to_string();
        for key in drop {
            text = set_key(&text, "sprites", name, key, None)?;
        }
        let word = kind.is_data().then(|| format!("\"{}\"", kind.name()));
        set_key(&text, "sprites", name, "kind", word.as_deref())
    }

    /// Set a sprite's mipmap chain: none, or one averaged as its alpha
    /// says. Writes `mipmaps` and `mip_alpha` together (the default,
    /// opacity, is left out).
    pub fn set_sprite_mipmaps(
        text: &str,
        name: &str,
        chain: Option<super::MipAlpha>,
    ) -> Result<String, String> {
        let alpha = chain
            .filter(|a| *a != super::MipAlpha::default())
            .map(|a| format!("\"{}\"", a.name()));
        let text = set_key(text, "sprites", name, "mip_alpha", None)?;
        let text = set_key(&text, "sprites", name, "mipmaps", chain.map(|_| "true"))?;
        match alpha {
            Some(a) => set_key(&text, "sprites", name, "mip_alpha", Some(&a)),
            None => Ok(text),
        }
    }

    /// Set or remove (`None`) a sprite's color-vision icon (`cvd_icon =
    /// "sprites/x"` of `[sprites.<name>]`, issue #96): the sprite drawn with
    /// it while the player's color-vision mode is on. Keeps every other
    /// line.
    pub fn set_sprite_icon(text: &str, name: &str, icon: Option<&str>) -> Result<String, String> {
        let value = match icon {
            None => None,
            Some(i) => {
                let ok = i.strip_prefix("sprites/").is_some_and(|n| {
                    !n.is_empty() && !n.contains(|c: char| c == '"' || c.is_whitespace())
                });
                if !ok {
                    return Err(format!("cvd_icon `{i}` (a sprite: sprites/<name>)"));
                }
                if i == format!("sprites/{name}") {
                    return Err(format!("`sprites/{name}` can't be its own icon"));
                }
                Some(format!("\"{i}\""))
            }
        };
        set_key(text, "sprites", name, "cvd_icon", value.as_deref())
    }

    /// Set or remove (`None`) a key of `[sounds.<name>]` / `[music.<name>]`
    /// (`kind`) that is the same on every platform: `quality` (0..=10),
    /// `stream` and `loop` (`true`/`false`) or `bus` (a bus label, written
    /// quoted), and the caption's keys (issue #96): `caption` (a string-table
    /// key, written quoted), `important` and `direction` (`true`/`false`),
    /// `caption_priority` (0..=255), `caption_seconds` (more than 0, at most
    /// 60) — what the editor's audio inspector writes. Keeps every other
    /// line.
    pub fn set_audio_key(
        text: &str,
        kind: &str,
        name: &str,
        key: &str,
        value: Option<&str>,
    ) -> Result<String, String> {
        let value = match (key, value) {
            (
                "quality" | "stream" | "loop" | "bus" | "caption" | "important" | "direction"
                | "caption_priority" | "caption_seconds",
                None,
            ) => None,
            ("caption", Some(k)) => {
                let k = k.trim();
                if k.is_empty() || k.contains(char::is_whitespace) || k.contains('"') {
                    return Err(format!(
                        "caption `{k}` (a string-table key, like cap.whistle)"
                    ));
                }
                Some(format!("\"{k}\""))
            }
            ("important" | "direction", Some(v @ ("true" | "false"))) => Some(v.to_string()),
            ("important" | "direction", Some(v)) => {
                return Err(format!("{key} `{v}` (true or false)"));
            }
            ("caption_priority", Some(v)) => {
                let p: u8 = v
                    .parse()
                    .map_err(|_| format!("caption_priority `{v}` (0 to 255)"))?;
                Some(p.to_string())
            }
            ("caption_seconds", Some(v)) => {
                let t: f32 = v
                    .parse()
                    .map_err(|_| format!("caption_seconds `{v}` is not a number"))?;
                if !(t > 0.0 && t <= 60.0) {
                    return Err(format!("caption_seconds {t} (more than 0, at most 60)"));
                }
                Some(v.to_string())
            }
            ("quality", Some(v)) => {
                let q: f32 = v
                    .parse()
                    .map_err(|_| format!("quality `{v}` is not a number"))?;
                if !(0.0..=10.0).contains(&q) {
                    return Err(format!("quality {q} (0 to 10)"));
                }
                Some(v.to_string())
            }
            ("stream" | "loop", Some(v @ ("true" | "false"))) => Some(v.to_string()),
            ("stream" | "loop", Some(v)) => return Err(format!("{key} `{v}` (true or false)")),
            ("bus", Some(b)) => {
                if trino_core::Bus::from_label(b).is_none_or(|b| b == trino_core::Bus::Master) {
                    return Err(format!("bus `{b}` (music, sfx, voice, ambience, ui)"));
                }
                Some(format!("\"{b}\""))
            }
            (other, _) => {
                return Err(format!(
                    "`{other}` is not an audio key (quality, stream, loop, bus, caption, \
                     important, direction, caption_priority, caption_seconds)"
                ));
            }
        };
        set_key(text, kind, name, key, value.as_deref())
    }

    /// Set or remove (`None`) one platform's entry of a per-platform audio
    /// key of `[sounds.<name>]` / `[music.<name>]`: `codec` (`"vadpcm"`,
    /// ..., written quoted) or `sample_rate` (a number). A value shared by
    /// every platform (`codec = "pcm"`) becomes a table first, so the other
    /// platforms keep it; an empty table removes the line. The table is
    /// written in platform order (pc, n64, 3ds, web), keys that name no
    /// platform kept after them.
    pub fn set_audio_platform(
        text: &str,
        kind: &str,
        name: &str,
        key: &str,
        platform: crate::Platform,
        value: Option<&str>,
    ) -> Result<String, String> {
        let literal = match (key, value) {
            ("codec" | "sample_rate", None) => None,
            ("codec", Some(c)) => {
                if c != "auto" && crate::audio::Codec::parse(c).is_none() {
                    return Err(format!(
                        "codec `{c}` (auto, pcm, vorbis, vadpcm, opus, dspadpcm)"
                    ));
                }
                Some(toml::Value::String(c.to_string()))
            }
            ("sample_rate", Some(r)) => {
                let r: u32 = r
                    .parse()
                    .map_err(|_| format!("sample_rate `{r}` is not a whole number"))?;
                if !(4_000..=96_000).contains(&r) {
                    return Err(format!("sample_rate {r} (4000 to 96000)"));
                }
                Some(toml::Value::Integer(r as i64))
            }
            (other, _) => {
                return Err(format!(
                    "`{other}` is not a per-platform audio key (codec, sample_rate)"
                ));
            }
        };
        let current = table_value(text, kind, name, key)?;
        // (key as written, value), in file order.
        let mut entries: Vec<(String, toml::Value)> = match current {
            None => Vec::new(),
            Some(v) => {
                let parsed = toml::from_str::<toml::Table>(&format!("v = {v}"))
                    .ok()
                    .and_then(|mut t| t.remove("v"))
                    .ok_or_else(|| format!("`[{kind}.{name}]`: `{key}` doesn't parse"))?;
                match parsed {
                    toml::Value::Table(t) => t.into_iter().collect(),
                    // The Web falls back to the PC's value.
                    shared => [
                        crate::Platform::Pc,
                        crate::Platform::N64,
                        crate::Platform::N3ds,
                    ]
                    .iter()
                    .map(|p| (p.key().to_string(), shared.clone()))
                    .collect(),
                }
            }
        };
        entries.retain(|(k, _)| crate::Platform::parse(k) != Some(platform));
        if let Some(v) = literal {
            entries.push((platform.key().to_string(), v));
        }
        let order = |k: &str| {
            crate::Platform::parse(k)
                .and_then(|p| crate::Platform::ALL.iter().position(|q| *q == p))
                .unwrap_or(crate::Platform::ALL.len())
        };
        entries.sort_by_key(|(k, _)| order(k));
        let value = (!entries.is_empty()).then(|| {
            let items: Vec<String> = entries.iter().map(|(k, v)| format!("{k} = {v}")).collect();
            format!("{{ {} }}", items.join(", "))
        });
        set_key(text, kind, name, key, value.as_deref())
    }

    /// Append `[groups.<name>]` (issue #56) unless it is there already
    /// (or is `boot`, which needs none).
    pub fn add_group(text: &str, name: &str) -> Result<String, String> {
        if !valid_name(name) {
            return Err(format!(
                "`{name}` is not a group name (lowercase letters, digits, `_`, `-`)"
            ));
        }
        if declares(&read(text)?, "groups", name) || name == crate::groups::BOOT {
            return Ok(text.to_string());
        }
        let mut out = text.trim_end().to_string();
        out.push_str(&format!("\n\n[groups.{name}]\n"));
        Ok(out)
    }

    /// Put the asset `logical` (`models/boar`) in `groups`, declaring the
    /// new ones (`[groups.<g>]`): what the editor's group chips and `cargo
    /// xtask assets group` write. No groups, or `boot` alone, removes the
    /// key (boot is the default). Keeps every other line.
    pub fn set_groups(text: &str, logical: &str, groups: &[String]) -> Result<String, String> {
        let (kind, name) = logical
            .split_once('/')
            .ok_or_else(|| format!("`{logical}`: a logical path, such as `models/boar`"))?;
        if !matches!(
            kind,
            "sprites" | "sounds" | "music" | "models" | "fonts" | "blobs" | "scenes" | "particles"
        ) {
            return Err(format!("`{logical}`: `{kind}` assets have no groups"));
        }
        let mut list: Vec<&str> = Vec::new();
        for g in groups {
            if !list.contains(&g.as_str()) {
                list.push(g);
            }
        }
        let value = (!(list.is_empty() || list == [crate::groups::BOOT])).then(|| {
            let items: Vec<String> = list.iter().map(|g| format!("\"{g}\"")).collect();
            format!("[{}]", items.join(", "))
        });
        let mut out = text.to_string();
        if value.is_some() {
            for g in &list {
                out = add_group(&out, g)?;
            }
        }
        set_key(&out, kind, name, "groups", value.as_deref())
    }

    /// `[kind.name]` written under a header of its own, which is where a key
    /// is edited line by line.
    fn header_table<'d>(doc: &'d Document<&str>, kind: &str, name: &str) -> Option<&'d Table> {
        let kind = doc.as_table().get(kind)?.as_table_like()?;
        let table = kind.get(name)?.as_table()?;
        (!table.is_implicit() && !table.is_dotted()).then_some(table)
    }

    /// Where `key` (`events.walk`, say) of `table` is written: its name and
    /// its whole value, over as many lines as that takes.
    fn entry(table: &Table, key: &str) -> Option<(Range<usize>, Range<usize>)> {
        let parts = Key::parse(key).ok()?;
        let (last, path) = parts.split_last()?;
        let mut table = table;
        for part in path {
            table = table
                .get(part.get())?
                .as_table()
                .filter(|t| t.is_dotted())?;
        }
        let (key, item) = table.get_key_value(last.get())?;
        Some((key.span()?, item.as_value()?.span()?))
    }

    /// The byte after the last value written under the header of `table`.
    fn last_value(table: &Table) -> usize {
        let ends = table.iter().filter_map(|(_, item)| match item {
            Item::Value(v) => v.span().map(|s| s.end),
            Item::Table(t) if t.is_dotted() => Some(last_value(t)),
            _ => None,
        });
        ends.max().unwrap_or(0)
    }

    /// The raw value text of `key` in `[kind.name]`, if set.
    fn table_value(
        text: &str,
        kind: &str,
        name: &str,
        key: &str,
    ) -> Result<Option<String>, String> {
        let doc = read(text)?;
        let table = header_table(&doc, kind, name)
            .ok_or_else(|| format!("`{kind}/{name}` not found in the manifest"))?;
        Ok(entry(table, key).map(|(_, value)| text[value].to_string()))
    }

    /// Set (`Some`, a TOML value) or remove (`None`) `key` in
    /// `[kind.name]`, keeping every other line.
    fn set_key(
        text: &str,
        kind: &str,
        name: &str,
        key: &str,
        value: Option<&str>,
    ) -> Result<String, String> {
        let doc = read(text)?;
        let table = header_table(&doc, kind, name).ok_or_else(|| {
            let what = kind.trim_end_matches('s');
            format!("{what} `{name}` not found in the manifest")
        })?;
        let at = entry(table, key).map(|(k, v)| line_of(text, k.start)..=line_of(text, v.end));
        let mut lines: Vec<String> = text.lines().map(String::from).collect();
        match (at, value) {
            (Some(at), Some(v)) => {
                lines.splice(at, [format!("{key} = {v}")]);
            }
            (Some(at), None) => {
                lines.drain(at);
            }
            (None, Some(v)) => {
                let header = table.span().map_or(0, |s| s.end);
                let after = line_of(text, header.max(last_value(table))) + 1;
                lines.insert(after, format!("{key} = {v}"));
            }
            (None, None) => return Ok(text.to_string()),
        }
        let mut out = lines.join("\n");
        out.push('\n');
        Ok(out)
    }

    /// Write `new` over the manifest at `path`, which reads `old`, as an edit
    /// of the tables `asked` (`("models", "set/rock")`), unless [`check`]
    /// refuses it: the file is then left as it was. The manifest as it now
    /// loads, or `None` while what kept the old one from loading is still in
    /// it.
    pub fn write(
        path: &Path,
        old: &str,
        new: &str,
        asked: &[(&str, &str)],
    ) -> Result<Option<super::Manifest>, String> {
        let manifest = check(path, old, new, asked)?;
        // (A link is written through: a file renamed over it would end it.)
        let file = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        crate::bake::write_if_changed(&file, new.as_bytes())?;
        Ok(manifest)
    }

    /// What [`write`] asks of an edit, without writing it: for who has a file
    /// to put in place first. Refused when it [`loads`] does not take it or
    /// it changes more than was asked.
    pub fn check(
        path: &Path,
        old: &str,
        new: &str,
        asked: &[(&str, &str)],
    ) -> Result<Option<super::Manifest>, String> {
        let manifest = loads(path, old, new)?;
        if !only(old, new, asked) {
            return Err(format!(
                "not written: the edit of {asked:?} would change other entries of {}; \
                 edit it by hand",
                path.display()
            ));
        }
        Ok(manifest)
    }

    /// Whether `new` may take the place of `old` as the manifest at `path`:
    /// both are TOML, and `new` loads unless `old` (not an empty one) did not
    /// either, which is mended an edit at a time.
    pub fn loads(path: &Path, old: &str, new: &str) -> Result<Option<super::Manifest>, String> {
        read(old)?;
        let refused = |e| format!("not written, the manifest would not load: {e}");
        read(new).map_err(refused)?;
        match super::Manifest::parse(path, new) {
            Ok(manifest) => Ok(Some(manifest)),
            Err(_) if !old.is_empty() && super::Manifest::parse(path, old).is_err() => Ok(None),
            Err(e) => Err(refused(e)),
        }
    }

    /// `new` differs from `old` in the tables `asked` alone, and in groups it
    /// declares.
    fn only(old: &str, new: &str, asked: &[(&str, &str)]) -> bool {
        let read = |text| toml::from_str::<toml::Table>(text);
        let (Ok(mut old), Ok(mut new)) = (read(old), read(new)) else {
            return false;
        };
        for side in [&mut old, &mut new] {
            for (kind, name) in asked {
                if let Some(toml::Value::Table(t)) = side.get_mut(*kind) {
                    t.remove(*name);
                }
            }
        }
        let had = old.get("groups").and_then(|g| g.as_table());
        if let Some(toml::Value::Table(groups)) = new.get_mut("groups") {
            groups.retain(|g, _| had.is_some_and(|had| had.contains_key(g)));
        }
        for side in [&mut old, &mut new] {
            side.retain(|_, v| v.as_table().is_none_or(|t| !t.is_empty()));
        }
        old == new
    }

    /// Whether the manifest declares `kind/name`, however it is written. No
    /// for one that does not read: the edit that follows says why.
    pub fn has_table(text: &str, kind: &str, name: &str) -> bool {
        read(text).is_ok_and(|doc| declares(&doc, kind, name))
    }

    fn declares(doc: &Document<&str>, kind: &str, name: &str) -> bool {
        let kind = doc.as_table().get(kind).and_then(Item::as_table_like);
        kind.is_some_and(|t| t.contains_key(name))
    }

    /// Valid logical name: lowercase ASCII letters, digits, `_` and `-`.
    pub fn valid_name(name: &str) -> bool {
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
    }

    /// A valid name in folders: [`valid_name`]s with `/` between them (a
    /// material's or a prefab's, whose files may be in folders).
    pub fn valid_path(path: &str) -> bool {
        path.split('/').all(valid_name)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn clip_metadata_edits_round_trip_through_the_parser() {
            let text = "version = 1\n\n[models.strider]\nfile = \"models/s.glb\"\n\n[models.rock]\nfile = \"r.glb\"\n";
            let ev = vec![
                (0.25f32, "foot_l".to_string()),
                (0.5, "sfx:step".to_string()),
            ];
            let a = set_model_events(text, "strider", "walk", &ev).unwrap();
            let a = set_model_events(&a, "strider", "my clip", &[(1.0, "x\"y".into())]).unwrap();
            let a = set_model_root_motion(&a, "strider", &["walk".into()]).unwrap();
            assert!(a.contains("events.walk = [{ at = 0.25, name = \"foot_l\" }, { at = 0.5, name = \"sfx:step\" }]"), "{a}");
            let decl: toml::Value = toml::from_str(&a).unwrap();
            let m = &decl["models"]["strider"];
            assert_eq!(m["events"]["my clip"][0]["name"].as_str(), Some("x\"y"));
            assert_eq!(m["root_motion"][0].as_str(), Some("walk"));
            assert!(decl["models"]["rock"].get("events").is_none());
            // Through the real declaration type too.
            let parsed: crate::manifest::ModelDecl =
                toml::from_str(&toml::to_string(m).unwrap()).unwrap();
            assert_eq!(parsed.options().events["walk"], ev);
            // Empty lists remove the lines again.
            let b = set_model_events(&a, "strider", "walk", &[]).unwrap();
            let b = set_model_events(&b, "strider", "my clip", &[]).unwrap();
            let b = set_model_root_motion(&b, "strider", &[]).unwrap();
            assert_eq!(b, text);
        }

        #[test]
        fn event_edits_refuse_the_table_forms_instead_of_writing_invalid_toml() {
            let inline = "version = 1\n\n[models.s]\nfile = \"s.glb\"\nevents = { walk = [{ at = 0.0, name = \"a\" }] }\n";
            let e = set_model_events(inline, "s", "walk", &[(0.5, "b".into())]).unwrap_err();
            assert!(e.contains("events"), "{e}");
            let sub = "version = 1\n\n[models.s]\nfile = \"s.glb\"\n\n[models.s.events]\nwalk = [{ at = 0.0, name = \"a\" }]\n";
            assert!(set_model_events(sub, "s", "walk", &[(0.5, "b".into())]).is_err());
            assert!(set_model_events(sub, "s", "walk", &[]).is_err());
            // The dotted form (the repo's) stays editable, and a clip spelled
            // with quotes is the same key, not a duplicate.
            let dotted = "version = 1\n\n[models.s]\nfile = \"s.glb\"\nevents.\"walk\" = [{ at = 0.0, name = \"a\" }]\n";
            let out = set_model_events(dotted, "s", "walk", &[(0.5, "b".into())]).unwrap();
            let v: toml::Value = toml::from_str(&out).expect(&out);
            assert_eq!(
                v["models"]["s"]["events"]["walk"][0]["name"].as_str(),
                Some("b")
            );
            assert_eq!(out.matches("events.").count(), 1, "{out}");
            // A model that is missing is an error, not a silent no-op.
            assert!(set_model_events(dotted, "ghost", "walk", &[]).is_err());
        }

        #[test]
        fn group_edits_declare_groups_and_parse_back() {
            let text = "version = 1\n\n[models.rock]\nfile = \"models/rock.glb\"\n\n# hud\n[sprites.hud]\nfile = \"sprites/hud.png\"\nformats = { n64 = \"RGBA16\" }\n";
            let g = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            let one = set_groups(text, "models/rock", &g(&["level1", "level2", "level1"])).unwrap();
            assert!(one.contains(
                "[models.rock]\nfile = \"models/rock.glb\"\ngroups = [\"level1\", \"level2\"]\n\n# hud"
            ));
            assert!(
                one.ends_with("\n\n[groups.level1]\n\n[groups.level2]\n"),
                "{one}"
            );
            let m: crate::Manifest = toml::from_str(&one).unwrap();
            assert_eq!(m.groups_of("models/rock"), ["level1", "level2"]);
            assert_eq!(m.groups_of("sprites/hud"), ["boot"]);
            // A second asset into an existing group declares nothing new.
            let two = set_groups(&one, "sprites/hud", &g(&["level2"])).unwrap();
            assert_eq!(two.matches("[groups.level2]").count(), 1);
            // Back to boot: the key goes, the group declarations stay.
            let back = set_groups(&two, "models/rock", &g(&["boot"])).unwrap();
            let back = set_groups(&back, "sprites/hud", &[]).unwrap();
            assert!(!back.contains("groups = "));
            assert!(back.starts_with(text.trim_end()));
            assert!(set_groups(text, "models/ghost", &g(&["x"])).is_err());
            assert!(set_groups(text, "rock", &g(&["x"])).is_err());
            assert!(set_groups(text, "models/rock", &g(&["Bad Name"])).is_err());
            assert!(set_groups(text, "prefabs/rock", &g(&["x"])).is_err());
            assert_eq!(add_group(text, "boot").unwrap(), text);
        }

        #[test]
        fn an_asset_in_a_folder_is_found_under_its_quoted_header() {
            let text = "version = 1\n\n[models.\"set/rock\"]\nfile = \"r.glb\"\n\n[sprites.'ui/hud']\nfile = \"h.png\"\n";
            let g = vec!["level".to_string()];
            let out = set_groups(text, "models/set/rock", &g).unwrap();
            let out = set_groups(&out, "sprites/ui/hud", &g).unwrap();
            let m: crate::Manifest = toml::from_str(&out).unwrap();
            assert_eq!(m.groups_of("models/set/rock"), ["level"]);
            assert_eq!(m.groups_of("sprites/ui/hud"), ["level"]);
            assert!(has_table(text, "models", "set/rock"));
            assert!(!has_table(text, "models", "rock"));
        }

        #[test]
        fn the_events_table_of_a_model_in_a_folder_is_left_as_it_is() {
            for head in ["\"set/rock\"", "'set/rock'"] {
                let text = format!(
                    "version = 1\n\n[models.{head}]\nfile = \"r.glb\"\n\n\
                     [models.{head}.events]\nrun = [{{ at = 0.0, name = \"a\" }}]\n"
                );
                let e = set_model_events(&text, "set/rock", "run", &[(0.5, "b".into())]);
                let e = e.expect_err("a second definition of the clip");
                assert!(e.contains("[models.\"set/rock\".events]"), "{e}");
                assert!(set_model_events(&text, "set/rock", "run", &[]).is_err());
            }
        }

        #[test]
        fn a_value_written_over_several_lines_is_replaced_whole() {
            let text = "version = 1\n\n[models.\"set/rock\"]\nfile = \"r.glb\"\n\
                        groups = [\n    \"level\",\n]\n\n# hud\n[groups.level]\n";
            let other = vec!["other".to_string()];
            let out = set_groups(text, "models/set/rock", &other).unwrap();
            let m: crate::Manifest = toml::from_str(&out).expect(&out);
            assert_eq!(m.groups_of("models/set/rock"), ["other"]);
            assert!(!out.contains("\"level\","), "{out}");
            let back = set_groups(text, "models/set/rock", &[]).unwrap();
            assert_eq!(
                back,
                "version = 1\n\n[models.\"set/rock\"]\nfile = \"r.glb\"\n\n# hud\n[groups.level]\n"
            );
            // Lines of a value may begin like a header: the table goes on.
            let nested = "[models.rock]\nfile = \"r.glb\"\nextra = [\n[1],\n[2],\n]\n";
            let out = set_model_ao(nested, "rock", Some("true")).unwrap();
            assert_eq!(out, format!("{nested}ao = true\n"));
        }

        #[test]
        fn a_model_in_a_folder_can_be_given_another_file() {
            let text = "version = 1\n\n[models.\"set/rock\"]\nfile = \"r.glb\" # proxy\n";
            let out = set_model_file(text, "set/rock", "models/rock.glb").unwrap();
            let m: crate::Manifest = toml::from_str(&out).expect(&out);
            assert_eq!(m.models["set/rock"].file, "models/rock.glb");
        }

        #[test]
        fn a_manifest_that_is_not_toml_is_refused_at_once_with_its_line() {
            let mut text =
                String::from("version = 1\n\n[models.rock]\nfile = \"r.glb\"\nskinning = smooth\n");
            for i in 0..2000 {
                text.push_str(&format!("\n[models.m{i}]\nfile = \"m.glb\"\n"));
            }
            let refused = |edited: Result<String, String>| {
                let e = edited.unwrap_err();
                assert!(e.contains("not valid TOML (line 5)"), "{e}");
                assert_eq!(READS.replace(0), 1);
            };
            READS.set(0);
            refused(set_model_ao(&text, "rock", Some("true")));
            refused(set_model_file(&text, "rock", "b.glb"));
            refused(set_model_events(&text, "rock", "run", &[]));
            refused(set_groups(&text, "models/rock", &["a".into()]));
            refused(add_model(&text, "new", "n.glb"));
            refused(write(Path::new("manifest.toml"), &text, &text, &[]).map(|_| String::new()));
        }

        #[test]
        fn a_long_list_does_not_have_the_file_read_again_for_each_of_its_lines() {
            let list: String = (0..2000).map(|i| format!("  \"g{i}\",\n")).collect();
            let head = "[sprites.hud]\nfile = \"h.png\"\n";
            let text = format!("{head}groups = [\n{list}]\nmin_psnr = 1.0\n");
            READS.set(0);
            let out = set_groups(&text, "sprites/hud", &[]).unwrap();
            assert_eq!(out, format!("{head}min_psnr = 1.0\n"));
            assert_eq!(READS.replace(0), 1);
            let out = set_texture_key(&text, "sprites", "hud", "quality", Some("low")).unwrap();
            assert_eq!(out, format!("{text}quality = \"low\"\n"));
            assert_eq!(READS.get(), 1);
        }

        #[test]
        fn a_header_with_a_comment_after_it_is_the_same_table() {
            let text = "version = 1\n\n[models.rock] # mine\nfile = \"a.glb\"\n";
            assert!(has_table(text, "models", "rock"));
            let said = add_model(text, "rock", "b.glb").unwrap_err();
            assert!(said.contains("already exists"), "{said}");
            let out = set_model_file(text, "rock", "b.glb").unwrap();
            assert_eq!(out, text.replace("a.glb", "b.glb"));
        }

        #[test]
        fn a_key_inside_a_value_is_not_the_tables_own() {
            let text = "[models.rock]\nao = {\nfile = \"inner\",\n}\nfile = \"a.glb\"\n";
            let out = set_model_file(text, "rock", "b.glb").unwrap();
            assert_eq!(out, text.replace("a.glb", "b.glb"));
        }

        #[test]
        fn a_manifest_with_two_defects_is_mended_one_at_a_time() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("manifest.toml");
            let sprite = |name: &str| {
                format!("[sprites.{name}]\nfile = \"{name}.png\"\ncvd_icon = \"sprites/gone\"\n")
            };
            let old = format!("version = 1\n\n{}\n{}", sprite("a"), sprite("b"));
            std::fs::write(&path, &old).unwrap();
            let mend = |name: &str, text: &str| {
                let new = set_sprite_icon(text, name, None).unwrap();
                let loaded = write(&path, text, &new, &[("sprites", name)]).unwrap();
                assert_eq!(std::fs::read_to_string(&path).unwrap(), new);
                (new, loaded.is_some())
            };
            let (text, loaded) = mend("a", &old);
            assert!(!loaded, "the other is still there");
            assert!(mend("b", &text).1, "and now it loads");
        }

        #[cfg(unix)]
        #[test]
        fn a_manifest_that_is_a_link_stays_one() {
            let dir = tempfile::tempdir().unwrap();
            let (real, link) = (
                dir.path().join("kept.toml"),
                dir.path().join("manifest.toml"),
            );
            let old = "version = 1\n\n[models.a]\nfile = \"a.glb\"\n";
            std::fs::write(&real, old).unwrap();
            std::os::unix::fs::symlink(&real, &link).unwrap();
            let new = old.replace("a.glb", "b.glb");
            write(&link, old, &new, &[("models", "a")]).unwrap();
            assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
            assert_eq!(std::fs::read_to_string(&real).unwrap(), new);
        }

        #[test]
        fn a_manifest_that_would_not_load_or_would_change_more_is_not_written() {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("manifest.toml");
            let old =
                "version = 1\n\n[models.a]\nfile = \"a.glb\"\n\n[models.b]\nfile = \"b.glb\"\n";
            std::fs::write(&path, old).unwrap();
            let asked = [("models", "a")];
            let refused = |new: &str, why: &str| {
                let e = write(&path, old, new, &asked).unwrap_err();
                assert!(e.contains(why), "{e}");
                assert_eq!(std::fs::read_to_string(&path).unwrap(), old);
            };
            let twice = format!("{old}\n[models.a]\nfile = \"c.glb\"\n");
            refused(&twice, "would not load");
            refused(&old.replace("b.glb", "c.glb"), "other entries");
            refused(
                &old.replace("\n[models.b]\nfile = \"b.glb\"\n", ""),
                "other entries",
            );
            let new = old.replace("a.glb\"", "a.glb\"\ngroups = [\"x\"]") + "\n[groups.x]\n";
            write(&path, old, &new, &asked).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), new);
        }

        #[test]
        fn set_model_ao_adds_replaces_and_removes_only_that_line() {
            let text = "# top\nversion = 1\n\n[models.rock]\nfile = \"models/rock.glb\"\n\n# a crate\n[models.crate]\nfile = \"models/crate.glb\"\nanim_fps = 12.0\n";
            let added = set_model_ao(text, "rock", Some("{ strength = 0.8 }")).unwrap();
            assert!(added.contains(
                "[models.rock]\nfile = \"models/rock.glb\"\nao = { strength = 0.8 }\n\n# a crate"
            ));
            let parsed: crate::Manifest = toml::from_str(&added).unwrap();
            assert!(parsed.models["rock"].options().ao.is_some());
            assert!(parsed.models["crate"].options().ao.is_none());
            let replaced = set_model_ao(&added, "rock", Some("true")).unwrap();
            assert!(replaced.contains("ao = true\n") && !replaced.contains("strength"));
            // The last table: appended at its end.
            let last = set_model_ao(text, "crate", Some("true")).unwrap();
            assert!(last.ends_with("anim_fps = 12.0\nao = true\n"));
            let removed = set_model_ao(&replaced, "rock", None).unwrap();
            assert_eq!(removed, text);
            assert_eq!(set_model_ao(text, "rock", None).unwrap(), text);
            assert!(set_model_ao(text, "ghost", None).is_err());
        }

        #[test]
        fn set_model_lods_writes_a_line_that_loads_and_takes_it_away() {
            use crate::simplify::{LockMode, LodGenDecl};
            let text = "version = 1\n\n[models.rock]\nfile = \"models/rock.glb\"\n\n[models.hut]\nfile = \"models/hut.glb\"\n";
            let path = Path::new("assets/manifest.toml");
            let asked = [("models", "rock")];
            for (decl, line) in [
                (
                    LodGenDecl::default(),
                    "lods = { error = [0.004, 0.012, 0.04] }",
                ),
                (
                    LodGenDecl {
                        levels: Some(2),
                        error: vec![0.01, 1.0],
                        lock: LockMode::All,
                    },
                    "lods = { levels = 2, error = [0.01, 1.0], lock = \"all\" }",
                ),
            ] {
                let new = set_model_lods(text, "rock", Some(&decl.to_toml())).unwrap();
                assert!(new.contains(line), "{new}");
                let m = check(path, text, &new, &asked).unwrap().unwrap();
                assert_eq!(m.models["rock"].lods.as_ref(), Some(&decl));
                assert_eq!(m.models["rock.lod1"].generated.as_ref().unwrap().of, "rock");
                assert_eq!(set_model_lods(&new, "rock", None).unwrap(), text);
            }
            // One the bake would refuse is refused before the file is written.
            let bad = set_model_lods(text, "rock", Some("{ error = [0.02, 0.01] }")).unwrap();
            let e = check(path, text, &bad, &asked).unwrap_err();
            assert!(e.contains("level 2"), "{e}");
        }

        #[test]
        fn texture_edits_touch_one_key_and_parse_back() {
            let text = "version = 1\n\n[sprites.grass]\nfile = \"sprites/grass.png\"\nformats = { n64 = \"CI8\" }\n\n# fonts\n[fonts.ui]\nfile = \"fonts/ui.ttf\"\n";
            let a = set_texture_format(text, "sprites", "grass", "3ds", Some("ETC1")).unwrap();
            assert!(
                a.contains("formats = { 3ds = \"ETC1\", n64 = \"CI8\" }\n\n# fonts"),
                "{a}"
            );
            let b = set_texture_format(&a, "sprites", "grass", "3ds", Some("auto")).unwrap();
            let c = set_texture_key(&b, "sprites", "grass", "quality", Some("high")).unwrap();
            let d = set_texture_key(&c, "sprites", "grass", "min_psnr", Some("38")).unwrap();
            let m: crate::Manifest = toml::from_str(&d).unwrap();
            let s = m.sprites["grass"].settings(crate::Platform::N3ds);
            assert_eq!(s.format.as_deref(), Some("auto"));
            assert_eq!(
                (s.quality, s.min_psnr),
                (crate::texture::Quality::High, Some(38.0))
            );
            // A font gets its own table; removing the last entry drops the
            // line.
            let f = set_texture_format(&d, "fonts", "ui", "pc", Some("BC3")).unwrap();
            assert!(
                f.ends_with("[fonts.ui]\nfile = \"fonts/ui.ttf\"\nformats = { pc = \"BC3\" }\n"),
                "{f}"
            );
            let g = set_texture_format(&f, "fonts", "ui", "pc", None).unwrap();
            assert_eq!(g, d);
            let back = set_texture_key(&d, "sprites", "grass", "min_psnr", None).unwrap();
            let back = set_texture_key(&back, "sprites", "grass", "quality", None).unwrap();
            let back = set_texture_format(&back, "sprites", "grass", "3ds", None).unwrap();
            assert_eq!(back, text);
            assert!(set_texture_format(text, "sprites", "ghost", "pc", None).is_err());
            assert!(set_texture_key(text, "sprites", "grass", "file", Some("x")).is_err());
            // The mipmap chain: both keys together, read back, removed.
            use trino_core::mip::MipAlpha;
            let mut last = text.to_string();
            for chain in [
                Some(MipAlpha::Data),
                Some(MipAlpha::Opacity),
                Some(MipAlpha::Data),
                None,
            ] {
                last = set_sprite_mipmaps(&last, "grass", chain).unwrap();
                let m: crate::Manifest = toml::from_str(&last).unwrap();
                let s = &m.sprites["grass"];
                assert_eq!(s.chain(), chain, "{last}");
                assert!(s.check_mip_alpha().is_ok());
                assert_eq!(last.contains("mip_alpha"), chain == Some(MipAlpha::Data));
            }
            assert_eq!(last, text);
            assert!(set_sprite_mipmaps(text, "ghost", None).is_err());
            // The color-vision icon (issue #96): written, read back, removed.
            let i = set_sprite_icon(text, "grass", Some("sprites/stripes")).unwrap();
            assert!(i.contains("cvd_icon = \"sprites/stripes\""), "{i}");
            let m: crate::Manifest = toml::from_str(&i).unwrap();
            assert_eq!(
                m.sprites["grass"].cvd_icon.as_deref(),
                Some("sprites/stripes")
            );
            assert_eq!(set_sprite_icon(&i, "grass", None).unwrap(), text);
            for bad in ["stripes", "sprites/", "sprites/a b", "sprites/grass"] {
                assert!(set_sprite_icon(text, "grass", Some(bad)).is_err(), "{bad}");
            }
            assert!(set_sprite_icon(text, "ghost", Some("sprites/x")).is_err());
        }

        #[test]
        fn audio_edits_touch_one_key_and_parse_back() {
            use crate::Platform;
            use crate::audio::Codec;
            let text = "version = 1\n\n[sounds.beep]\nfile = \"sounds/beep.wav\"\ncodec = \"pcm\"\n\n# music\n[music.theme]\nfile = \"music/theme.wav\"\n";
            // A shared codec becomes a table: the other platforms keep it.
            let a = set_audio_platform(
                text,
                "sounds",
                "beep",
                "codec",
                Platform::N64,
                Some("vadpcm"),
            )
            .unwrap();
            assert!(
                a.contains("codec = { pc = \"pcm\", n64 = \"vadpcm\", 3ds = \"pcm\" }\n\n# music"),
                "{a}"
            );
            let m: crate::Manifest = toml::from_str(&a).unwrap();
            let s = |m: &crate::Manifest, p| m.sounds["beep"].audio_settings(false, p).unwrap();
            assert_eq!(s(&m, Platform::N64).codec, Codec::Vadpcm);
            assert_eq!(
                s(&m, Platform::Web).codec,
                Codec::Pcm,
                "the Web takes the PC's"
            );
            // A table entry written as `n3ds` is replaced, not duplicated.
            let b = a.replace("3ds = ", "n3ds = ");
            let b = set_audio_platform(&b, "sounds", "beep", "codec", Platform::N3ds, Some("auto"))
                .unwrap();
            assert!(b.contains("3ds = \"auto\" }") && !b.contains("n3ds"), "{b}");
            // Music: a per-platform rate, then the shared keys.
            let c = set_audio_platform(
                text,
                "music",
                "theme",
                "sample_rate",
                Platform::N64,
                Some("22050"),
            )
            .unwrap();
            assert!(c.ends_with("sample_rate = { n64 = 22050 }\n"), "{c}");
            let c = set_audio_key(&c, "music", "theme", "quality", Some("6")).unwrap();
            let c = set_audio_key(&c, "music", "theme", "stream", Some("false")).unwrap();
            let c = set_audio_key(&c, "music", "theme", "bus", Some("ambience")).unwrap();
            let c = set_audio_key(&c, "music", "theme", "loop", Some("false")).unwrap();
            let m: crate::Manifest = toml::from_str(&c).unwrap();
            let t = m.music["theme"]
                .audio_settings(true, Platform::N64)
                .unwrap();
            assert_eq!(t.sample_rate, Some(22050));
            assert_eq!((t.quality, t.stream, t.looped), (6.0, false, false));
            assert_eq!(t.bus, trino_core::Bus::Ambience);
            // Removing the last entry and every key gives the text back.
            let d = set_audio_platform(&c, "music", "theme", "sample_rate", Platform::N64, None)
                .unwrap();
            let d = ["quality", "stream", "bus", "loop"].iter().fold(d, |t, k| {
                set_audio_key(&t, "music", "theme", k, None).unwrap()
            });
            assert_eq!(d, text);
            // Bad values never reach the file.
            assert!(set_audio_key(text, "music", "theme", "quality", Some("11")).is_err());
            assert!(set_audio_key(text, "music", "theme", "bus", Some("master")).is_err());
            assert!(set_audio_key(text, "music", "theme", "stream", Some("yes")).is_err());
            assert!(set_audio_key(text, "music", "theme", "file", Some("x")).is_err());
            // The caption's keys (issue #96) round-trip into the manifest's
            // fields, and come out again.
            let e = [
                ("caption", "cap.beep"),
                ("important", "true"),
                ("caption_priority", "200"),
                ("direction", "true"),
                ("caption_seconds", "2.5"),
            ]
            .iter()
            .fold(text.to_string(), |t, (k, v)| {
                set_audio_key(&t, "sounds", "beep", k, Some(v)).unwrap()
            });
            assert!(e.contains("caption = \"cap.beep\""), "{e}");
            let m: crate::Manifest = toml::from_str(&e).unwrap();
            let b = &m.sounds["beep"];
            assert_eq!(b.caption.as_deref(), Some("cap.beep"));
            assert_eq!(
                (
                    b.important,
                    b.caption_priority,
                    b.direction,
                    b.caption_seconds
                ),
                (Some(true), Some(200), Some(true), Some(2.5))
            );
            let back = [
                "caption",
                "important",
                "caption_priority",
                "direction",
                "caption_seconds",
            ]
            .iter()
            .fold(e, |t, k| {
                set_audio_key(&t, "sounds", "beep", k, None).unwrap()
            });
            assert_eq!(back, text);
            for (k, v) in [
                ("caption", "two words"),
                ("important", "yes"),
                ("caption_priority", "300"),
                ("caption_seconds", "0"),
                ("caption_seconds", "61"),
            ] {
                assert!(
                    set_audio_key(text, "sounds", "beep", k, Some(v)).is_err(),
                    "{k}={v}"
                );
            }
            assert!(
                set_audio_platform(text, "sounds", "beep", "codec", Platform::Pc, Some("mp3"))
                    .is_err()
            );
            assert!(
                set_audio_platform(
                    text,
                    "sounds",
                    "beep",
                    "sample_rate",
                    Platform::Pc,
                    Some("100")
                )
                .is_err()
            );
            assert!(set_audio_key(text, "sounds", "ghost", "loop", Some("true")).is_err());
        }

        #[test]
        fn add_and_retarget_keep_comments() {
            let text =
                "# header comment\nversion = 1\n\n[models.cube]\nfile = \"models/cube.glb\"\n";
            let added = add_model(text, "crate", "models/proxies/crate.prim.ron").unwrap();
            assert!(added.starts_with("# header comment"));
            assert!(has_table(&added, "models", "crate"));
            assert!(add_model(&added, "crate", "x").is_err());
            let moved = set_model_file(&added, "crate", "models/crate.glb").unwrap();
            assert!(moved.contains("[models.crate]\nfile = \"models/crate.glb\""));
            assert!(
                moved.contains("file = \"models/cube.glb\""),
                "other tables untouched"
            );
            let parsed: super::super::Manifest = toml::from_str(&moved).unwrap();
            assert_eq!(parsed.models["crate"].file, "models/crate.glb");
            assert!(valid_name("rock-02") && !valid_name("Rock") && !valid_name(""));
            assert!(valid_path("rock-02") && valid_path("props/cave/rock-02"));
            for bad in [
                "",
                "/rock",
                "props/",
                "props//rock",
                "../rock",
                "Props/rock",
            ] {
                assert!(!valid_path(bad), "{bad}");
            }
            let with_sprite =
                add_sprite(&moved, "bark", "sprites/imported/bark.png", "CI8").unwrap();
            let parsed: super::super::Manifest = toml::from_str(&with_sprite).unwrap();
            assert_eq!(parsed.sprites["bark"].formats["n64"], "CI8");
            assert!(add_sprite(&with_sprite, "bark", "x", "CI4").is_err());
            assert_eq!(name_from_stem("My Rock (2)"), "my-rock-2");
            assert!(valid_name(&name_from_stem("KayKit_Door v1")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(text: &str) -> Manifest {
        toml::from_str(text).unwrap()
    }

    #[test]
    fn the_web_takes_the_pcs_choices_and_its_own_formats() {
        let m = manifest(
            r#"
            version = 1
            [models.big]
            file = "big.glb"
            platforms = ["pc"]
            [models.tiny]
            file = "tiny.glb"
            platforms = ["n64"]
            [models.own]
            file = "own.glb"
            platforms = ["web"]
            [sprites.s]
            file = "s.png"
            formats = { web = "KTX2-ETC1S", pc = "BC1" }
            "#,
        );
        // A PC-only model is a Web model; a console-only one is not.
        assert!(m.models["big"].bakes_for(Platform::Web));
        assert!(!m.models["big"].bakes_for(Platform::N64));
        assert!(!m.models["tiny"].bakes_for(Platform::Web));
        assert!(
            m.models["own"].bakes_for(Platform::Web) && !m.models["own"].bakes_for(Platform::Pc)
        );
        // Texture formats are the Web's own (no fallback: BC1 is not one).
        assert_eq!(
            m.sprites["s"].format_for("s", Platform::Web).unwrap(),
            "KTX2-ETC1S"
        );
        let bad = manifest(
            "version = 1
[sprites.s]
file = \"s.png\"
formats = { web = \"BC1\" }
",
        );
        let e = bad.sprites["s"].format_for("s", Platform::Web).unwrap_err();
        assert!(e.contains("KTX2-UASTC"), "{e}");
        assert_eq!(Platform::parse("web"), Some(Platform::Web));
        assert_eq!(Platform::Web.fallback(), Some(Platform::Pc));
        assert_eq!(Platform::Web.default_texture_format(), Some("auto"));
    }

    #[test]
    fn a_tier_model_bakes_for_its_tier_only_and_a_console_model_for_both() {
        let m = manifest(
            r#"
            version = 1
            [models.crowd]
            file = "crowd.glb"
            platforms = ["n64_expanded", "n3ds_new"]
            [models.tiny]
            file = "tiny.glb"
            platforms = ["n64"]
            [models.every]
            file = "every.glb"
            "#,
        );
        use trino_scene::Target;
        let crowd = &m.models["crowd"];
        assert!(crowd.bakes_for(Target::N64Expanded) && crowd.bakes_for(Target::N3dsNew));
        assert!(!crowd.bakes_for(Platform::N64) && !crowd.bakes_for(Platform::N3ds));
        assert!(!crowd.bakes_for(Platform::Pc));
        let tiny = &m.models["tiny"];
        assert!(tiny.bakes_for(Platform::N64) && tiny.bakes_for(Target::N64Expanded));
        assert!(!tiny.bakes_for(Target::N3dsNew));
        for t in Target::EVERY {
            assert!(m.models["every"].bakes_for(t));
        }
        assert_eq!(Platform::of(Target::N64Expanded), Platform::N64);
        assert_eq!(Platform::of(Target::N3dsNew), Platform::N3ds);
        assert_eq!(
            Platform::N3ds.target_on(trino_core::HwTier::Expanded),
            Target::N3dsNew
        );
        assert_eq!(Platform::Pc.tiers(), &[trino_core::HwTier::Base]);
        assert_eq!(Platform::N64.tiers().len(), 2);
    }

    #[test]
    fn parses_minimal_manifest() {
        let m = manifest(
            r#"
            version = 1
            [sprites.player]
            file = "sprites/player.png"
            formats = { n64 = "CI4" }
            [sounds.beep]
            file = "sounds/beep.wav"
            "#,
        );
        assert_eq!(m.sprites.len(), 1);
        assert_eq!(m.sounds["beep"].file, "sounds/beep.wav");
    }

    #[test]
    fn n64_requires_explicit_format() {
        let m = manifest("version = 1\n[sprites.p]\nfile = \"p.png\"\n");
        let err = m.sprites["p"].format_for("p", Platform::N64).unwrap_err();
        assert!(err.contains("no format declared"), "{err}");
        // PC and 3DS fall back to auto.
        assert_eq!(
            m.sprites["p"].format_for("p", Platform::Pc).unwrap(),
            "auto"
        );
        assert_eq!(
            m.sprites["p"].format_for("p", Platform::N3ds).unwrap(),
            "auto"
        );
    }

    #[test]
    fn quality_and_min_psnr_are_validated_at_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("manifest.toml");
        let load = |extra: &str| {
            std::fs::write(
                &path,
                format!("version = 1\n[sprites.p]\nfile = \"p.png\"\n{extra}\n"),
            )
            .unwrap();
            Manifest::load(&path)
        };
        let m = load("quality = \"high\"\nmin_psnr = 38.5").unwrap();
        let s = m.sprites["p"].settings(Platform::N3ds);
        assert_eq!(s.quality, crate::texture::Quality::High);
        assert_eq!((s.format, s.min_psnr), (None, Some(38.5)));
        assert!(
            load("quality = \"ultra\"")
                .unwrap_err()
                .contains("low, normal, high")
        );
        assert!(load("min_psnr = -1.0").unwrap_err().contains("min_psnr"));
        // The chain's alpha.
        let chain = |extra: &str| load(extra).map(|m| m.sprites["p"].chain());
        assert_eq!(chain(""), Ok(None));
        assert_eq!(chain("mipmaps = true"), Ok(Some(MipAlpha::Opacity)));
        let data = "mipmaps = true\nmip_alpha = \"data\"";
        assert_eq!(chain(data), Ok(Some(MipAlpha::Data)));
        let e = chain("mipmaps = true\nmip_alpha = \"height\"").unwrap_err();
        assert!(
            e.contains("sprites/p") && e.contains("(opacity, data)"),
            "{e}"
        );
        let e = chain("mip_alpha = \"data\"").unwrap_err();
        assert!(e.contains("add `mipmaps = true`"), "{e}");
    }

    #[test]
    fn unsupported_format_is_an_error() {
        let m =
            manifest("version = 1\n[sprites.p]\nfile = \"p.png\"\nformats = { n64 = \"RGBA8\" }\n");
        let err = m.sprites["p"].format_for("p", Platform::N64).unwrap_err();
        assert!(err.contains("not supported"), "{err}");
    }
}
