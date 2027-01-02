//! The rendering contract between games and platform backends.
//!
//! Games never touch wgpu, libdragon or citro directly — they call these
//! methods with handles. Backends translate to their native API.
//!
//! Materials are **presets**, not free shaders: the N64 RDP cannot run
//! arbitrary shaders, so neither can Trino. Two layers:
//!
//! - [`Material`] picks the pipeline (`Sprite` / `VertexLit`).
//! - [`ModelParams`] carries the per-draw **surface** of a 3D draw — tint,
//!   emissive, [`Shading`] mode, double-sided, animation pose. All of it is
//!   evaluated by the engine's software T&L (`render3d::tessellate`), so
//!   every property works identically on PC, N64 and 3DS by construction.
//!   Material *files* (`assets/materials/*.material.ron`, editor + text) are
//!   resolved into `ModelParams` by the scene layer (`trino-scene`).
//!
//! `Material::Named` is reserved for per-platform presets and not wired to
//! any backend yet.

use crate::caps::Caps;
use crate::math::{Color, Rect, Vec2, Vec3};
use crate::math3d::Mat34;
use crate::text::PlacedGlyph;

/// Handle to a baked sprite/texture. Stable across live reloads: the ID is
/// derived from the asset's logical path, so a rebake swaps content in place.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct SpriteId(pub u32);

impl SpriteId {
    /// Handle from a logical asset path, e.g. `SpriteId::from_path("sprites/player")`.
    /// `const` — use it for game constants.
    pub const fn from_path(logical_path: &str) -> Self {
        SpriteId(crate::asset::asset_id(logical_path))
    }
}

/// Handle to a baked 3D model.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ModelId(pub u32);

impl ModelId {
    /// Handle from a logical asset path, e.g. `ModelId::from_path("models/cube")`.
    pub const fn from_path(logical_path: &str) -> Self {
        ModelId(crate::asset::asset_id(logical_path))
    }
}

/// Handle to a material preset declared in `platforms/*.toml`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct MaterialId(pub u16);

/// Rendering preset. The whole material system of the engine.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Material {
    /// Textured 2D quad, alpha-blended.
    #[default]
    Sprite,
    /// 3D geometry with per-vertex lighting (Fase 7). Surface properties
    /// come from [`ModelParams`].
    VertexLit,
    /// Reserved for per-platform presets (not wired to a backend yet).
    Named(MaterialId),
}

/// Per-draw sprite parameters. `Default` draws the sprite as-is.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SpriteParams {
    pub scale: Vec2,
    /// Rotation in radians around the sprite center.
    pub rotation: f32,
    pub tint: Color,
    pub flip_x: bool,
    pub flip_y: bool,
    /// Sub-rectangle of the sprite to draw, in sprite pixels (atlases,
    /// glyphs, animation strips). `None` draws the whole sprite. The drawn
    /// size is `region.size * scale`. Every backend maps it natively (rdpq
    /// blit `s0/t0/width/height` on N64, a sub-texture on 3DS, UVs on PC).
    pub region: Option<Rect>,
    /// How the sprite's texels are read (issue #249, ADR 0070), where
    /// [`crate::Caps::sprite_filter`] says so (the PC's native profile and
    /// the Web):
    ///
    /// - [`TexFilter::Default`] and [`TexFilter::Point`]: the nearest texel.
    ///   [`Renderer::set_texture_filter`] is about 3D draws and does not
    ///   change it.
    /// - [`TexFilter::Bilinear`]: the four texels around each pixel, never
    ///   one outside `region` (or outside the texture without one), flipped
    ///   or not; a region one texel wide is that texel's color. It reads the
    ///   texture's full size, not its mipmaps. The quad itself is still cut
    ///   at whole pixels: a shape that should turn smoothly needs a
    ///   transparent texel around it, inside `region`, with the shape's
    ///   color under the zero alpha.
    ///
    /// The consoles ignore it: the N64 and the 3DS keep the filter they
    /// always drew 2D with.
    pub filter: TexFilter,
}

impl SpriteParams {
    pub const DEFAULT: SpriteParams = SpriteParams {
        scale: Vec2::ONE,
        rotation: 0.0,
        tint: Color::WHITE,
        flip_x: false,
        flip_y: false,
        region: None,
        filter: TexFilter::Default,
    };
}

impl Default for SpriteParams {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Handle to a baked bitmap font (`[fonts.*]` in the manifest; logical path
/// `fonts/<name>`). The font's atlas is registered as a sprite under the
/// same numeric handle, so `SpriteId(font.0)` draws the raw atlas.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FontId(pub u32);

impl FontId {
    pub const fn from_path(logical_path: &str) -> Self {
        FontId(crate::asset::asset_id(logical_path))
    }
}

/// Horizontal alignment of each text line relative to the draw position.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum TextAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// Per-draw text parameters. `Default` draws white, 1:1, left-aligned.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TextParams {
    /// Pixel scale (integer scales stay crisp on every target).
    pub scale: f32,
    pub tint: Color,
    pub align: TextAlign,
}

impl TextParams {
    pub const DEFAULT: TextParams = TextParams {
        scale: 1.0,
        tint: Color::WHITE,
        align: TextAlign::Left,
    };

    pub const fn tinted(tint: Color) -> Self {
        TextParams {
            tint,
            ..Self::DEFAULT
        }
    }
}

impl Default for TextParams {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// What [`Renderer::draw_text_fx`] does to a whole block of text on top of
/// [`TextParams`]: turn it and outline it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TextFx {
    /// Turns the laid-out block (every line and its alignment), radians,
    /// clockwise on screen like [`SpriteParams::rotation`].
    pub rotation: f32,
    /// The point the block turns about, pixels from the draw position
    /// (zero: the position [`TextAlign`] aligns around, at the first line's
    /// top).
    pub origin: Vec2,
    pub outline: Option<TextOutline>,
}

impl TextFx {
    pub const DEFAULT: TextFx = TextFx {
        rotation: 0.0,
        origin: Vec2::ZERO,
        outline: None,
    };
}

impl Default for TextFx {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// A text outline drawn as eight copies of the text, moved `width` screen
/// pixels up, down, left, right and diagonally, all of them under all of the
/// text (so one glyph's outline never covers its neighbor). The copies are
/// tinted `color`, which multiplies the font's texels like any tint: a white
/// font gives exactly `color`. It costs eight sprites per glyph.
///
/// The outlined text blends as one, so it fades as one: a pixel a glyph
/// covers gets the glyph's color at the text tint's alpha, a pixel only the
/// outline covers gets `color` at its alpha times the text's, and nothing
/// shows through. While either alpha is under 255, a texel counts as covered
/// from half alpha up (an antialiased font's edges harden for the fade) and
/// it costs eighteen sprites per glyph.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct TextOutline {
    pub width: f32,
    pub color: Color,
}

/// What a [`Renderer::draw_text_fx`] callback changes about one glyph.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct GlyphPose {
    /// Pixels, in the text's own axes (it turns with [`TextFx::rotation`]).
    pub offset: Vec2,
    /// Radians about the glyph's center, added to the block's.
    pub rotation: f32,
    /// Multiplies [`TextParams::scale`], about the glyph's center.
    pub scale: Vec2,
}

impl GlyphPose {
    /// The glyph where the layout put it.
    pub const IDENTITY: GlyphPose = GlyphPose {
        offset: Vec2::ZERO,
        rotation: 0.0,
        scale: Vec2::ONE,
    };
}

impl Default for GlyphPose {
    fn default() -> Self {
        Self::IDENTITY
    }
}

/// One corner of a [`Renderer::draw_triangles_2d`] triangle.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Vertex2d {
    /// Screen pixels, top-left origin, like [`Renderer::draw_sprite`].
    pub pos: Vec2,
    /// Texel coordinates in the texture's pixels, like
    /// [`SpriteParams::region`]; ignored without a texture.
    pub uv: Vec2,
    /// Multiplies the texture (alpha blends); the whole color without one.
    pub color: Color,
}

impl Vertex2d {
    /// An untextured corner.
    pub const fn new(pos: Vec2, color: Color) -> Self {
        Vertex2d {
            pos,
            uv: Vec2::ZERO,
            color,
        }
    }

    /// The same corner sampling the texture at `uv`.
    pub const fn textured(pos: Vec2, uv: Vec2, color: Color) -> Self {
        Vertex2d { pos, uv, color }
    }
}

/// Per-draw billboard parameters (see [`Renderer::draw_billboard`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct BillboardParams {
    /// World-space size of the quad.
    pub size: Vec2,
    /// Screen-space roll, radians.
    pub rotation: f32,
    /// Multiplies the texture (alpha too) — fades, color variation.
    pub tint: Color,
    /// Sprite sub-rectangle in pixels (flipbook frames); `None` = whole
    /// sprite.
    pub region: Option<Rect>,
}

impl BillboardParams {
    pub const DEFAULT: BillboardParams = BillboardParams {
        size: Vec2::ONE,
        rotation: 0.0,
        tint: Color::WHITE,
        region: None,
    };
}

impl Default for BillboardParams {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// What the previous frame cost — read by budget HUDs (the editor's Game
/// view) and compared against [`Caps`]. Backends that don't count return
/// zeros.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct FrameStats {
    /// 3D triangles rasterized (after culling/clipping/subdivision).
    pub tris: u32,
    /// Sprite draws (text glyphs and billboards included).
    pub sprites: u32,
    /// `draw_model*` calls that reached the T&L (culled or not).
    pub models: u32,
    /// Largest single texture (bytes, at the target's texel size) bound
    /// this frame — the TMEM pressure on N64.
    pub max_texture_bytes: u32,
    /// Software T&L work behind `tris` (vertex transforms, clipping,
    /// depth splits, culls) — deterministic, so tests pin it per scene.
    pub tnl: crate::render3d::TnlStats,
    /// Draws of a model or sprite that is not resident: its group is not
    /// loaded ([`crate::Platform::load_group`]), the platform doesn't bake it,
    /// or the handle is wrong. They draw nothing.
    pub not_loaded: u32,
    /// The shadows drawn ([`crate::shadow::ShadowStats`]).
    pub shadows: crate::shadow::ShadowStats,
    /// How many pictures the top screen got and why
    /// ([`crate::stereo::StereoStats`], issue #63). The other counters sum
    /// both eyes' work.
    pub stereo: crate::stereo::StereoStats,
    /// [`Renderer::draw_mesh`] calls that reached the T&L (also counted in
    /// `models`).
    pub dynamic_meshes: u32,
    /// [`Renderer::draw_mesh`] calls that drew nothing: the target takes
    /// no dynamic meshes ([`Caps::max_dynamic_vertices`]), or the mesh
    /// failed [`crate::DynamicMesh::check`] (a NaN, an index out of range,
    /// too many vertices), or the frame had too many of them.
    pub dynamic_rejected: u32,
    /// Render targets drawn this frame ([`Renderer::begin_target`] …
    /// [`Renderer::end_target`]); their draws count in the fields above.
    pub targets: u32,
    /// [`Renderer::begin_target`] calls refused (see its docs), on the
    /// backends that draw targets.
    pub targets_rejected: u32,
    /// [`Renderer::write_texture`] calls that uploaded, since the frame
    /// before, and the bytes of their pixels: 0 while every version stands.
    pub texture_uploads: u32,
    pub texture_upload_bytes: u32,
}

/// How a 3D surface reacts to light. Evaluated per vertex by the engine's
/// software T&L — identical on every target.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Shading {
    /// Smooth per-vertex lighting from the mesh normals.
    #[default]
    Gouraud,
    /// One light value per triangle (face normal): the faceted low-poly look,
    /// whatever normals the mesh was exported with.
    Flat,
    /// No lighting: vertex color × tint, full bright (signs, sky, glow).
    Unlit,
}

/// Handle to an animation clip baked into a model (`ClipId::from_name("walk")`).
/// Same FNV-1a identity as asset handles, over the clip name.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ClipId(pub u32);

impl ClipId {
    pub const fn from_name(name: &str) -> Self {
        ClipId(crate::asset::asset_id(name))
    }
}

/// Which pose to draw an animated model in: a clip and a time in seconds.
/// Looping clips wrap; one-shot clips clamp to their last frame.
///
/// `blend` crossfades toward a second clip (idle → walk → run without
/// popping): each joint's translation/rotation/scale is interpolated
/// between the two sampled poses by `weight` before the hierarchy is
/// composed — two extra sample reads per joint, no extra vertex work.
///
/// `over` (issue #65) mixes a third clip over the first two's result: an
/// animation graph fading out of a blend space ([`crate::anim`]). The
/// pose is `lerp(lerp(clip, blend, blend.weight), over, over.weight)`;
/// weight 0 ([`AnimBlend::NONE`]) is off. Not an `Option`: its floats are
/// always initialized, so no N64 code path can read a denormal payload.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct AnimRef {
    pub clip: ClipId,
    pub time: f32,
    pub blend: Option<AnimBlend>,
    pub over: AnimBlend,
    /// Foot IK (issue #65, [`crate::anim::FootIk`]): the ground under each
    /// foot; [`IkPose::NONE`](crate::anim::IkPose::NONE) is the clip's pose.
    pub ik: crate::anim::IkPose,
    /// A layered pose (issue #112): `k` is entry `k - 1` of the renderer's
    /// pose table this frame ([`Renderer::push_pose`]), which the backend
    /// draws instead of the three clips above (they are the pose folded to
    /// the base N64's tier: what a backend without the table draws). 0: none.
    /// From [`AnimRef::JOINTS`] up: a pose the game gave as matrices
    /// ([`Renderer::push_joint_pose`]).
    pub pose: u16,
}

/// Second clip of a crossfade (see [`AnimRef::blend`]).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct AnimBlend {
    pub clip: ClipId,
    pub time: f32,
    /// 0 = only [`AnimRef::clip`], 1 = only this clip. Clamped to 0..1.
    pub weight: f32,
}

impl AnimBlend {
    /// No clip (`AnimRef::over` off).
    pub const NONE: AnimBlend = AnimBlend {
        clip: ClipId(0),
        time: 0.0,
        weight: 0.0,
    };
}

impl AnimRef {
    /// The first [`pose`](AnimRef::pose) slot of the table of joint matrices.
    pub const JOINTS: u16 = 0x8000;

    /// Play `clip` at `time` seconds.
    pub const fn new(clip: ClipId, time: f32) -> Self {
        AnimRef {
            clip,
            time,
            blend: None,
            over: AnimBlend::NONE,
            ik: crate::anim::IkPose::NONE,
            pose: 0,
        }
    }

    /// With foot IK ([`crate::anim::FootIk::pose`]).
    pub const fn with_ik(self, ik: crate::anim::IkPose) -> Self {
        AnimRef { ik, ..self }
    }

    /// Crossfade toward `clip` (at its own `time`) by `weight` (0..1).
    pub const fn blend_to(self, clip: ClipId, time: f32, weight: f32) -> Self {
        AnimRef {
            blend: Some(AnimBlend { clip, time, weight }),
            ..self
        }
    }
}

/// Per-draw model parameters — the **surface material** of a 3D draw.
/// `Default` draws the model as-is (lit, opaque, back faces culled).
///
/// Found stress-testing a cube-world game: without a per-draw tint every
/// color variation of a model needs its own baked mesh (five identical
/// doors differing only in slab color). The other fields grew from the same
/// principle: a material is data applied at draw time, never a new mesh.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ModelParams {
    /// Multiplies the mesh's vertex colors (white = unchanged), applied
    /// before lighting. Alpha multiplies vertex alpha.
    pub tint: Color,
    /// Added after lighting (black = none): glow that ignores the light.
    pub emissive: Color,
    pub shading: Shading,
    /// Draw back faces too (thin geometry: leaves, flags, planes).
    pub double_sided: bool,
    /// Pose for models with a baked skeleton; `None` = bind pose.
    pub anim: Option<AnimRef>,
    /// Texture for meshes with UVs (overrides the model's baked default;
    /// `None` = use the default). One texture per draw: on the N64 it must
    /// fit TMEM (4 KB) and be power-of-two sized to tile. Ignored by meshes
    /// without UVs.
    pub texture: Option<SpriteId>,
    /// Per-draw colors for the mesh's color slots (TMDL `SLOT`): a vertex
    /// in slot `s` (1..=4) has its RGB multiplied by `palette[s - 1]`
    /// before tint and lighting; slot 0 keeps its baked color. One model
    /// drawn many times with different skin, hair or clothing colors.
    /// `None`, or a mesh without slots, draws the baked colors. See
    /// [`Palette`].
    pub palette: Option<Palette>,
    /// Shininess, 0 (matte) to 255 (mirror-like): the strength and
    /// tightness of specular highlights from the global light and local
    /// lights. Specular exists only on the per-pixel tier
    /// ([`crate::LightTier::PerPixel`], PC); per-vertex targets ignore it.
    pub gloss: u8,
    /// How the texture is sampled (textured meshes only).
    pub filter: TexFilter,
    /// A detail texture multiplied over the texture (textured meshes only;
    /// see [`DetailTexture`] for its N64 budget). On a [`water`](Self::water)
    /// surface it is the second flowing layer, blended half and half.
    pub detail: Option<DetailTexture>,
    /// A water surface (swell, ripples, flowing layers, Fresnel): see
    /// [`crate::water`]. `None` = a plain surface.
    pub water: Option<crate::water::Water>,
    /// What this draw casts while the frame has shadows
    /// ([`Renderer::set_shadows`], [`crate::shadow`]): a blob, its shape,
    /// or the tier's pick. Doesn't change the draw itself.
    pub shadow: crate::shadow::ShadowCast,
    /// How the draw's color meets what is behind it: [`Blend::Alpha`] (the
    /// default: opaque, or blended by the tint's and the vertices' alpha),
    /// [`Blend::Add`] (light added: sparks, flames, glows, lasers) or
    /// [`Blend::Multiply`] (multiplies what is behind it: shadows, tints,
    /// stains, where [`crate::Caps::draw_modes`] is true). Ignored by water
    /// surfaces, which blend their own way.
    pub blend: Blend,
    /// Up to three textures over [`texture`](Self::texture), weighed by a
    /// control texture and blended by height, with relief on the per-pixel
    /// tier ([`crate::layers`], Bongo-Kart #82). Textured meshes only. The
    /// PC's native profile and the Web blend them
    /// ([`crate::Caps::surface_layers`]); the consoles and the PC's console
    /// profiles draw the base alone. [`crate::LayersId::NONE`] = the
    /// texture as always. An id from [`Renderer::surface_layers`] (two bytes
    /// in the padding: every draw carries `ModelParams`, the set is 44).
    ///
    /// Or a stylized liquid ([`crate::liquid`], ADR 0073), whose id is from
    /// [`Renderer::liquid`]: slime, lava, a waterfall. It has its own mask and
    /// colors, so [`texture`](Self::texture) and [`detail`](Self::detail) do
    /// nothing with it. Set it with [`crate::LiquidSurface::over`], which
    /// also has the plain color of the targets that draw no liquid.
    pub layers: crate::layers::LayersId,
    /// Which submesh of the model this draw is (issue #177, ADR 0059): `0`
    /// draws **every** submesh, each with its own baked texture and this
    /// draw's other fields (a backend loops over
    /// [`Mesh::submesh_draws`](crate::Mesh::submesh_draws)); `n` >= 1 draws
    /// submesh `n - 1` alone. A model without a `SUBM` section is one
    /// submesh: `0` and `1` draw all of it, `2` and up nothing. Set it with
    /// [`only_submesh`](Self::only_submesh); one material per submesh is
    /// [`Renderer::draw_model_submeshes`]. One byte, in the padding.
    pub submesh: u8,
    /// How many times [`emissive`](Self::emissive) shines (issue #186, ADR
    /// 0065): past 1 it is brighter than white in the post stack's float
    /// target, so bloom picks it up, and without post it stays white where
    /// a dark texture would have dimmed it. PC native and Web; the consoles
    /// draw the color alone. One byte, in the padding.
    pub emissive_strength: crate::surface::EmissiveStrength,
    /// How metallic the surface is, 0 (not at all) to 255: its highlights
    /// take its color and the lights' diffuse fades, the ambient stays
    /// ([`crate::surface`]). Give it some [`gloss`](Self::gloss), or there is
    /// no highlight to color and it only gets darker. The per-pixel tier
    /// (PC native and Web); per-vertex targets, unlit draws and water ignore
    /// it. One byte, in the padding.
    pub metal: u8,
    /// Marks of the draw (issue #186, ADR 0066):
    /// [`DrawFlags::DECAL`](crate::DrawFlags::DECAL) for a mark lying on
    /// another surface, [`DrawFlags::CLAMP`](crate::DrawFlags::CLAMP) for a
    /// texture that stops at its edges, on every target and ignored by
    /// water; [`DrawFlags::NO_SHADOW_RECEIVE`](crate::DrawFlags::NO_SHADOW_RECEIVE)
    /// for a draw the sun's mapped shadow leaves alone;
    /// [`DrawFlags::BLEND`](crate::DrawFlags::BLEND) for one that blends at
    /// full alpha too. Its place among the translucent draws is here as well
    /// ([`with_order`](Self::with_order)).
    pub flags: crate::surface::DrawFlags,
    /// How fast the texture moves over the draw, in repeats per second
    /// (issue #186, ADR 0066): conveyor belts, waterfalls, energy fields.
    /// Its clock is [`Renderer::set_water`]'s `time`. Every target. The
    /// whole draw's: a [`SubmeshSurface`] has none. Ignored by untextured
    /// draws and by water, which flows by itself.
    pub uv_scroll: crate::surface::UvScroll,
}

/// The surface of one submesh (issue #177, ADR 0059): the fields of a
/// [`ModelParams`] a *material* sets, which differ from one submesh of a
/// model to the next. [`Renderer::draw_model_submeshes`] draws submesh `i`
/// with `surfaces[i]` over the call's params; everything a material does
/// not set (pose, palette, shadows, water) stays the call's.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SubmeshSurface {
    /// Replaces [`ModelParams::tint`].
    pub tint: Color,
    /// Replaces [`ModelParams::emissive`].
    pub emissive: Color,
    pub shading: Shading,
    pub double_sided: bool,
    /// Replaces [`ModelParams::texture`]; `None` keeps the submesh's baked one.
    pub texture: Option<SpriteId>,
    pub gloss: u8,
    pub filter: TexFilter,
    pub detail: Option<DetailTexture>,
    pub blend: Blend,
    /// Replaces [`ModelParams::emissive_strength`].
    pub emissive_strength: crate::surface::EmissiveStrength,
    pub metal: u8,
    /// Replaces [`ModelParams::flags`].
    pub flags: crate::surface::DrawFlags,
    /// Replaces [`ModelParams::layers`]: the submesh's own layers or maps
    /// ([`Renderer::surface`], issue #365). [`crate::LayersId::NONE`] keeps
    /// the call's.
    pub layers: crate::layers::LayersId,
}

impl SubmeshSurface {
    /// The submesh surface a material's [`ModelParams`] carries.
    pub const fn of(p: &ModelParams) -> Self {
        SubmeshSurface {
            tint: p.tint,
            emissive: p.emissive,
            shading: p.shading,
            double_sided: p.double_sided,
            texture: p.texture,
            gloss: p.gloss,
            filter: p.filter,
            detail: p.detail,
            blend: p.blend,
            emissive_strength: p.emissive_strength,
            metal: p.metal,
            flags: p.flags.material(),
            layers: p.layers,
        }
    }

    /// `base` with this surface: the params of one submesh's draw (its
    /// [`ModelParams::submesh`] is still the caller's to set,
    /// [`ModelParams::only_submesh`]).
    pub const fn over(&self, base: &ModelParams) -> ModelParams {
        ModelParams {
            tint: self.tint,
            emissive: self.emissive,
            shading: self.shading,
            double_sided: self.double_sided,
            texture: self.texture,
            gloss: self.gloss,
            filter: self.filter,
            detail: self.detail,
            blend: self.blend,
            emissive_strength: self.emissive_strength,
            metal: self.metal,
            // Whether it receives shadows is the whole draw's.
            flags: self.flags.material().with(base.flags.draw()),
            layers: if self.layers.is_none() {
                base.layers
            } else {
                self.layers
            },
            ..*base
        }
    }
}

/// How a 3D draw's color combines with the frame ([`ModelParams::blend`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Blend {
    /// Opaque where the tint and the vertices are; blended by their alpha
    /// where they aren't (`src·a + dst·(1 − a)`).
    #[default]
    Alpha,
    /// Added to the frame, weighted by alpha: `dst + src·a` (Bongo-Kart
    /// #179, ADR 0043 §2). Black adds nothing, so a spark's sprite needs no
    /// alpha. Depth tested, never written; drawn after the batch's opaque
    /// triangles, back to front with its blended ones. Every target:
    ///
    /// - PC and Web: a blend pipeline (`One` on the destination); with the
    ///   post stack's HDR target a sum past white keeps its light, and
    ///   bloom picks it up.
    /// - 3DS: `GPU_BLEND_ADD` with `GPU_ONE` on the destination (saturates).
    /// - N64: the RDP's additive blender (`RDPQ_BLENDER_ADDITIVE`). The RDP
    ///   doesn't saturate: a sum past white wraps toward black. Keep
    ///   additive colors dim (half intensity or less) where they overlap
    ///   bright things on the N64.
    ///
    /// The consoles' hardware T&L paths (the N64's RSP, the 3DS's PICA200)
    /// leave additive draws to the CPU T&L: keep them small there. The PC's
    /// and the Web's GPU T&L takes them (issue #226), each copy placed among
    /// the batch's translucent draws by the view depth of its bounding
    /// sphere's center, as a translucent copy is. Between themselves
    /// additive draws give the same sum in any order.
    ///
    /// So on the PC and the Web a copy is wholly behind a translucent
    /// surface or wholly in front of it, even where it crosses it: a deep
    /// additive mesh (a cone of light through a window) is not dimmed only
    /// where it is behind the glass, as it was when each triangle had its
    /// own place. Split the mesh where it crosses, into two models or two
    /// submeshes drawn apart, to give each part its own (ADR 0016 §14).
    Add,
    /// Multiplies what is behind it: `dst · (src · a + 1 − a)` (issue #222,
    /// ADR 0085). White (`1, 1, 1`) or zero alpha leaves the frame untouched;
    /// full-alpha black turns it black. Depth tested, never written; drawn
    /// after the batch's opaque draws, sorted with the translucent and
    /// additive ones by [`ModelParams::order`] then distance. Fog fades the
    /// draw toward white (multiplying by 1) instead of the fog color, in
    /// both base and linear light.
    ///
    /// Where [`crate::Caps::draw_modes`] is true (PC native and the Web),
    /// both in encoded blending and under
    /// [`Renderer::set_linear_blend`]. The consoles and the PC's console
    /// profiles ignore it (falling back to opaque/alpha).
    Multiply,
}

/// How a draw's texture is sampled ([`ModelParams::filter`]; for a 2D
/// sprite, see [`SpriteParams::filter`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum TexFilter {
    /// The target's default (see [`Renderer::set_texture_filter`]): the
    /// RDP's 3-point bilinear on the N64, bilinear on the 3DS, nearest on
    /// the PC's native profile.
    #[default]
    Default,
    /// Nearest texel: crisp pixel art (RDP `FILTER_POINT`, `GPU_NEAREST`).
    Point,
    /// Smooth: the RDP's 3-point bilinear on the N64 (and its PC look),
    /// bilinear elsewhere.
    Bilinear,
}

/// A second texture multiplied over a draw's texture ([`ModelParams::
/// detail`]): fine grain that hides the magnification of a small texture.
/// It tiles `2^scale_log2` times per repeat of the base texture, over the
/// same UVs (the N64's detail tile: `TILE1` shifted, 2-cycle combiner).
///
/// Budget on the N64: base and detail share TMEM's 4 KB, so the detail
/// should be a small intensity texture (`I4`, e.g. 32×32 = 512 bytes) and
/// the base a non-palette one (a `CI4`/`CI8` palette takes TMEM's upper
/// half). A pair that doesn't fit draws without the detail there; the PC's
/// strict mode panics on it.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct DetailTexture {
    pub sprite: SpriteId,
    /// Detail repeats per base repeat, as a power of two (0..=4).
    pub scale_log2: u8,
}

impl DetailTexture {
    /// Largest [`DetailTexture::scale_log2`] (the RDP tile shift).
    pub const MAX_SCALE_LOG2: u8 = 4;

    /// `sprite` repeating `2^scale_log2` times per base repeat (clamped).
    pub const fn new(sprite: SpriteId, scale_log2: u8) -> Self {
        DetailTexture {
            sprite,
            scale_log2: if scale_log2 > Self::MAX_SCALE_LOG2 {
                Self::MAX_SCALE_LOG2
            } else {
                scale_log2
            },
        }
    }

    /// UV multiplier of the detail layer.
    pub fn scale(&self) -> f32 {
        (1u32 << self.scale_log2.min(Self::MAX_SCALE_LOG2)) as f32
    }
}

/// Four per-draw colors for the color slots 1..=4 of a mesh
/// ([`ModelParams::palette`]). Each channel multiplies the vertex color as
/// `(vertex * entry + 127) / 255` (white keeps the vertex color exactly,
/// the same rounding as material tint stacking), so artists paint slot
/// regions white with their shading and the palette color comes out
/// shaded. The entries' alpha is ignored: vertex alpha stays as baked
/// (translucency is the tint's job).
pub type Palette = [Color; 4];

impl ModelParams {
    /// These params at `order` among the batch's translucent and additive
    /// draws, -8 to 7 (clamped): the lower is drawn first, under the others,
    /// and distance decides only between equal orders
    /// ([`DrawFlags::with_order`](crate::DrawFlags::with_order), issue #222,
    /// ADR 0082). It moves no water. Among opaque draws it changes the cost
    /// and not the picture: they go from near to far, and one at a higher
    /// order after the others, as a sky that is mostly hidden should
    /// (ADR 0090 §6).
    ///
    /// **One batch only.** These end it, and what comes after is over it
    /// whatever its order: any 2D draw ([`Renderer::fill_rect`], a sprite,
    /// text), any [`Renderer::set_camera`], with the camera already set too,
    /// a [`Renderer::set_linear_blend`] that changes `scene`, and a change of
    /// screen or of render target. A light, lamps or a scissor don't.
    ///
    /// Where [`crate::Caps::draw_order`] says so.
    pub const fn with_order(self, order: i8) -> Self {
        ModelParams {
            flags: self.flags.with_order(order),
            ..self
        }
    }

    /// The draw's place among the translucent ones
    /// ([`with_order`](Self::with_order)).
    pub const fn order(&self) -> i8 {
        self.flags.order()
    }

    pub const DEFAULT: ModelParams = ModelParams {
        tint: Color::WHITE,
        emissive: Color::BLACK,
        shading: Shading::Gouraud,
        double_sided: false,
        anim: None,
        texture: None,
        palette: None,
        gloss: 0,
        filter: TexFilter::Default,
        detail: None,
        water: None,
        shadow: crate::shadow::ShadowCast::None,
        blend: Blend::Alpha,
        layers: crate::layers::LayersId::NONE,
        submesh: 0,
        emissive_strength: crate::surface::EmissiveStrength::ONE,
        metal: 0,
        flags: crate::surface::DrawFlags::NONE,
        uv_scroll: crate::surface::UvScroll::NONE,
    };

    /// These parameters for submesh `i` (0-based) alone: what a backend
    /// draws once per submesh when [`submesh`](Self::submesh) is 0. An
    /// index past [`crate::MAX_SUBMESHES`] selects nothing.
    pub const fn only_submesh(self, i: usize) -> Self {
        let n = i.saturating_add(1);
        ModelParams {
            submesh: if n > u8::MAX as usize {
                u8::MAX
            } else {
                n as u8
            },
            ..self
        }
    }

    /// Default surface with a tint — the common case in game code.
    pub const fn tinted(tint: Color) -> Self {
        ModelParams {
            tint,
            ..Self::DEFAULT
        }
    }
}

impl Default for ModelParams {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// One copy of a mesh in [`Renderer::draw_model_instances`]: where it is,
/// and what it changes in the call's [`ModelParams`].
///
/// - `tint` **multiplies** the call's tint per channel, alpha included, as
///   `(a * b + 127) / 255` (white keeps it exactly, the rounding of material
///   tint stacking): a crowd in one call, each copy its own shade.
/// - `palette_index` 0 keeps the call's [`ModelParams::palette`]; `k` ≥ 1
///   takes entry `k - 1` of the `palettes` given to
///   [`Renderer::draw_model_instances_with`] (an index past them keeps the
///   call's palette too). Per copy a byte, not 16: a GPU path uploads the
///   palette table once per call.
///
/// What a copy draws is exactly a [`Renderer::draw_model_matrix`] with
/// [`Instance::params`]: the default implementation is that loop.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Instance {
    pub matrix: Mat34,
    pub tint: Color,
    pub palette_index: u8,
}

impl Instance {
    /// A copy at `matrix` with the call's tint and palette.
    pub const fn new(matrix: Mat34) -> Self {
        Instance {
            matrix,
            tint: Color::WHITE,
            palette_index: 0,
        }
    }

    /// The copy's surface: `params` with this copy's tint and palette
    /// ([`Instance`] has the rules).
    pub fn params(&self, params: &ModelParams, palettes: &[Palette]) -> ModelParams {
        let mul = |a: u8, b: u8| ((a as u16 * b as u16 + 127) / 255) as u8;
        let (a, b) = (params.tint, self.tint);
        let palette = match self.palette_index {
            0 => params.palette,
            k => palettes.get(k as usize - 1).copied().or(params.palette),
        };
        ModelParams {
            tint: Color::rgba(mul(a.r, b.r), mul(a.g, b.g), mul(a.b, b.b), mul(a.a, b.a)),
            palette,
            ..*params
        }
    }
}

/// 3D placement. Euler rotation in radians (XYZ order).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Transform3 {
    pub position: Vec3,
    pub rotation: Vec3,
    pub scale: Vec3,
}

impl Default for Transform3 {
    fn default() -> Self {
        Transform3 {
            position: Vec3::ZERO,
            rotation: Vec3::ZERO,
            scale: Vec3::ONE,
        }
    }
}

impl Transform3 {
    /// Model matrix for the software T&L pipeline.
    pub fn matrix(&self) -> crate::math3d::Mat34 {
        crate::math3d::Mat34::from_rotation_scale_translation(
            self.rotation,
            self.scale,
            self.position,
        )
    }
}

/// One of a target's screens. [`Top`](Screen::Top) is the main screen on
/// every target: the only one on PC native and the N64, the 3DS's top
/// screen, and the picture games are created with. [`Bottom`](Screen::Bottom)
/// is the second screen: the 3DS touch screen (320×240), simulated by the
/// PC's 3DS profile, absent on single-screen targets
/// ([`Renderer::screen_size`] is `None` there).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[repr(u8)]
pub enum Screen {
    #[default]
    Top = 0,
    Bottom = 1,
}

impl Screen {
    /// The low-level index ([`Renderer::set_screen`],
    /// [`InputState::pointer_screen`](crate::InputState::pointer_screen)).
    #[inline]
    pub const fn index(self) -> u8 {
        self as u8
    }

    /// The screen with that index, if there is such a screen.
    #[inline]
    pub const fn from_index(index: u8) -> Option<Screen> {
        match index {
            0 => Some(Screen::Top),
            1 => Some(Screen::Bottom),
            _ => None,
        }
    }
}

/// Have `model` ready on the GPU before its first draw (issue #287). In a
/// browser a mesh goes up with the first draw that shows it; a door that opens
/// on a hall full of new ones holds that frame. Call it for them behind the
/// loading screen, or a few a frame while the player walks up. Nothing to do
/// on the other targets, whose meshes are there from the load on.
#[inline]
pub fn preload_model(r: &mut dyn Renderer, model: ModelId) {
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    r.preload_model(model);
    #[cfg(any(target_os = "none", target_os = "horizon"))]
    let _ = (r, model);
}

/// One of the two draws of a change of detail ([`Renderer::set_lod_fade`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LodFade {
    /// How much of the level that comes is there, 0..=255.
    pub amount: u8,
    /// This draw is the level that goes: it has the pixels the other has not.
    pub out: bool,
}

impl LodFade {
    /// Does the draw have the pixel at `x`, `y`? The reference the shaders
    /// follow: a 4x4 ordered pattern, so that at every amount the two levels
    /// share the pixels out with none twice and none left.
    pub fn has(self, x: u32, y: u32) -> bool {
        // The Bayer matrix by its bits: x^y and y, interleaved.
        let (a, b) = ((x ^ y) & 3, y & 3);
        let rank = (a & 1) << 3 | (b & 1) << 2 | (a & 2) | (b & 2) >> 1;
        (rank * 16 + 8 < self.amount as u32) != self.out
    }
}

/// What every platform backend implements.
///
/// Call order per frame: `begin_frame` → any number of draws → `end_frame`.
/// With two screens: the [`Top`](Screen::Top) screen's draws, then
/// [`on_screen(Screen::Bottom)`](Renderer::on_screen) and the bottom's.
pub trait Renderer {
    /// The hardware budget of this backend (or of the simulated console when
    /// the PC backend runs a console profile).
    fn caps(&self) -> &Caps;

    fn begin_frame(&mut self, clear: Color);

    /// Draw a 2D sprite with its top-left corner at `pos` (pixels, internal
    /// resolution).
    fn draw_sprite(&mut self, sprite: SpriteId, pos: Vec2, params: &SpriteParams);

    /// Set the 3D camera for subsequent `draw_model` calls this frame.
    /// Backends without 3D content may keep the default no-op.
    fn set_camera(&mut self, _camera: &crate::render3d::Camera3) {}

    /// The camera's eye in the world (the last [`set_camera`](Self::set_camera)):
    /// what a face measures its distance from. `None`: the backend keeps
    /// none to show.
    fn camera_eye(&self) -> Option<crate::math::Vec3> {
        None
    }

    /// The pose for `model` with `face`'s expressions on top of `anim`
    /// (issue #397, [`crate::anim::face`]), for [`ModelParams::anim`]. It
    /// turns the face joints of `anim`'s pose and pushes the result
    /// ([`push_joint_pose`](Self::push_joint_pose)), so ask again every
    /// frame. `anim` itself where the target shows drawings
    /// ([`crate::caps::Caps::face_tier`]), the camera is past the face's
    /// distance from `world`'s head, or the model is not the rig's: then
    /// nothing is evaluated or kept. `world` is the draw's model matrix.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn pose_face(
        &mut self,
        model: ModelId,
        anim: Option<AnimRef>,
        world: &crate::math3d::Mat34,
        rig: &crate::anim::face::FaceRig<'_>,
        face: &crate::anim::face::Face,
    ) -> Option<AnimRef> {
        #[cfg(any(target_os = "none", target_os = "horizon"))]
        {
            let _ = (model, world, rig, face);
            anim
        }
        #[cfg(not(any(target_os = "none", target_os = "horizon")))]
        crate::anim::face::pose_face(self, model, anim, world, rig, face)
    }

    /// Draw `face`'s drawings on the cells tier (the consoles, the PC's
    /// console profiles): the `eyes` and `mouth` plates, textured with the
    /// cells the face shows now (the neutral ones past its distance), over
    /// the model in the ordinary way; `params` for the rest (tint, shading).
    /// The plates are modeled where they are on the character;
    /// `head_world` is the head joint's world matrix
    /// ([`joint_world`](Self::joint_world)). Draws nothing on the joints tier.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn draw_face_cells(
        &mut self,
        eyes: ModelId,
        mouth: ModelId,
        head_world: &crate::math3d::Mat34,
        rig: &crate::anim::face::FaceRig<'_>,
        face: &crate::anim::face::Face,
        params: &ModelParams,
    ) {
        crate::anim::face::draw_face_cells(self, eyes, mouth, head_world, rig, face, params);
    }

    /// Set the light (direction, colors, ambient) and fog used by
    /// subsequent `draw_model` calls. Persists across frames until changed;
    /// starts as [`crate::render3d::DEFAULT_LIGHT`].
    fn set_light(&mut self, _light: &crate::render3d::Light) {}

    /// Set the point and spot lights for the next 3D draws (see
    /// [`crate::light`]): the first [`Caps::max_local_lights`] are used,
    /// per pixel or per vertex as [`Caps::light_tier`] says. **Cleared at
    /// `begin_frame`**: set them every frame (they usually move), before
    /// the draws they light. Draws made before the call keep the lights
    /// they had.
    fn set_local_lights(&mut self, _lights: &[crate::light::LocalLight]) {}

    /// A layered pose for the next draws (issue #112, [`crate::anim::AnimPose`]):
    /// the backend folds it to its [`Caps::anim_layers`], keeps it in a
    /// table **cleared at `begin_frame`** (append-only within a frame, so
    /// the returned slot stays valid until `end_frame`), and returns the
    /// [`AnimRef`] to put in [`ModelParams::anim`]: its `pose` slot points
    /// at the entry, its three clips are the pose folded to the base N64's
    /// tier. A pose that fits an `AnimRef` gets no slot (the old path, bit
    /// for bit). The default keeps no table: the folded `AnimRef`.
    fn push_pose(&mut self, pose: &crate::anim::AnimPose) -> AnimRef {
        pose.to_ref()
    }

    /// A pose the game made itself for the next draws (issue #179, ADR
    /// 0078): one model-space matrix per joint of `model`, in its joint
    /// order (where each joint **is**, as [`pose_joints`](Self::pose_joints)
    /// gives them for a clip; the backend applies the inverse bind matrices).
    /// Any affine matrix does: non-uniform scale, a squashed or flattened
    /// joint, a mirrored body. (A draw has one winding, that of most of its
    /// joints: where only a limb mirrors, one or three negative scales, that
    /// limb shows its inside. Bake it mirrored, or draw the pose with
    /// [`ModelParams::double_sided`].) The answer goes in
    /// [`ModelParams::anim`] of any draw of that model (whole, by submesh, instanced): the shadow, the lights, the
    /// layers and the markers follow the pose like a clip's. The matrices
    /// are read during the call. The table is **cleared at `begin_frame`**:
    /// push again every frame, and never keep the answer. One kept, or put on
    /// another model, draws the rest pose, with one warning per model.
    ///
    /// `bounds` is a model-space box `(min, max)` around the posed mesh, for
    /// the view's cull, the sorting and the shadow; `None` works one out
    /// from the joints. One too small makes the model vanish at the edge of
    /// the view.
    ///
    /// `None`, and nothing drawn or kept, when the model is not loaded or has
    /// no skeleton, `joints` is not one per joint, a number is NaN or
    /// infinite, or the target takes no such pose: the N64, where this
    /// default answers, and its profile on the PC.
    fn push_joint_pose(
        &mut self,
        _model: ModelId,
        _joints: &[crate::math3d::Mat34],
        _bounds: Option<(crate::math::Vec3, crate::math::Vec3)>,
    ) -> Option<AnimRef> {
        None
    }

    /// `model`'s pose for a draw with `world`, its spring joints (issue #399,
    /// ADR 0114) moved by `dt` seconds: the pose `anim` gives (graph, layers,
    /// foot IK, helper joints), `springs` over it, and the result through
    /// [`push_joint_pose`](Self::push_joint_pose). Once per character and
    /// frame, after [`begin_frame`](Self::begin_frame); the answer goes in
    /// [`ModelParams::anim`].
    ///
    /// At most [`Caps::max_spring_chains`] chains move. `anim` itself where
    /// none does: a console without springs, a weight of 0, a model without a
    /// `SPRG` section.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn pose_springs(
        &mut self,
        model: ModelId,
        anim: Option<AnimRef>,
        world: &crate::math3d::Mat34,
        springs: &mut dyn crate::anim::SpringSim,
        dt: f32,
    ) -> Option<AnimRef> {
        #[cfg(target_os = "none")]
        let _ = (model, world, springs, dt);
        #[cfg(not(target_os = "none"))]
        {
            let chains = self.caps().max_spring_chains as usize;
            if chains == 0 {
                return anim;
            }
            let mut joints = [crate::math3d::Mat34::IDENTITY; crate::render3d::POSE_JOINTS];
            // (A weight of 0 still goes through, to start again after it, but
            // without a pose.)
            let n = match springs.weight() > 0.0 {
                true => posed_joints(self, model, anim, &mut joints),
                false => 0,
            };
            let mut moved = false;
            self.inspect_model(model, &mut |mesh| {
                if let Some(rig) = mesh.spring_rig() {
                    springs.step(&rig, &mut joints[..n], world, dt, chains);
                    moved = n > 0;
                }
            });
            if moved && let Some(a) = self.push_joint_pose(model, &joints[..n], None) {
                return Some(a);
            }
        }
        anim
    }

    /// The model-space joint matrices this backend draws `model` with for
    /// `anim` (its pose table included), foot IK applied; the joint count
    /// (0: not loaded, not skinned, or a backend that can't say). The
    /// self-test hashes them across targets.
    fn pose_joints(
        &self,
        _model: ModelId,
        _anim: &AnimRef,
        _out: &mut [crate::math3d::Mat34],
    ) -> usize {
        0
    }

    /// Calls `f` with the parsed mesh of `model`, as this backend holds it
    /// (the baked markers and joint boxes live there). `false`: the model
    /// is not loaded, or the backend keeps no mesh to show. The provided
    /// [`joint_world`](Self::joint_world), [`marker_world`](Self::marker_world)
    /// and [`joint_bounds`](Self::joint_bounds) are built on it and on
    /// [`pose_joints`](Self::pose_joints).
    fn inspect_model(
        &self,
        _model: ModelId,
        _f: &mut dyn FnMut(&crate::render3d::Mesh<'_>),
    ) -> bool {
        false
    }

    /// Joint `joint`'s matrix in world space for a model drawn with `anim`
    /// (`None`: the rest pose) and `matrix` (the draw's model matrix:
    /// [`Transform3::matrix`], or the one given to `draw_model_matrix`):
    /// the pose [`pose_joints`](Self::pose_joints) reports, so a layered
    /// pose and foot IK count, put through `matrix`. `None`: the model has
    /// no joint `joint`, is not loaded, or the backend can't say. Usable
    /// between frames and from a headless run: it reads no frame state but
    /// the pose table of the frame being built.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn joint_world(
        &self,
        model: ModelId,
        joint: usize,
        anim: Option<AnimRef>,
        matrix: &crate::math3d::Mat34,
    ) -> Option<crate::math3d::Mat34> {
        let mut w = [crate::math3d::Mat34::IDENTITY; crate::render3d::POSE_JOINTS];
        let n = posed_joints(self, model, anim, &mut w);
        (joint < n).then(|| matrix.mul(&w[joint]))
    }

    /// The matrix in world space of the model's marker `name` (a glTF
    /// empty baked into `MRKR`, issue #180: a hand socket, a hinge, a pin)
    /// for a model drawn with `anim` and `matrix`, as
    /// [`joint_world`](Self::joint_world) takes them. A marker under no
    /// joint is `matrix` times its own. `None`: no such marker, the model
    /// is not loaded, or the backend can't say.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn marker_world(
        &self,
        model: ModelId,
        name: &str,
        anim: Option<AnimRef>,
        matrix: &crate::math3d::Mat34,
    ) -> Option<crate::math3d::Mat34> {
        let mut found = None;
        self.inspect_model(model, &mut |m| {
            found = m.marker(name).map(|k| (k.joint, k.local));
        });
        let (joint, local) = found?;
        match joint {
            None => Some(matrix.mul(&local)),
            Some(j) => self
                .joint_world(model, j, anim, matrix)
                .map(|w| w.mul(&local)),
        }
    }

    /// The box of the vertices joint `joint` owns, `(min, max)` in the
    /// joint's own space (move it with [`joint_world`](Self::joint_world)):
    /// for a hit test against a part, or "is the head inside the frame".
    /// Baked with the manifest's `joint_bounds = true`; `None`: not baked,
    /// the joint owns no vertex, or the model is not loaded.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn joint_bounds(
        &self,
        model: ModelId,
        joint: usize,
    ) -> Option<(crate::math::Vec3, crate::math::Vec3)> {
        let mut found = None;
        self.inspect_model(model, &mut |m| found = m.joint_bounds(joint));
        found
    }

    /// How wet the world looks, 0 (dry) to 1 (soaked): on the per-pixel
    /// tier (PC), surfaces facing up darken and turn glossy, mirroring the
    /// lights in highlights. Per-vertex targets ignore it. Cleared at
    /// `begin_frame`, like the local lights.
    fn set_wetness(&mut self, _wetness: f32) {}

    /// The id of a set of surface layers for [`ModelParams::layers`]
    /// ([`crate::layers`], ADR 0047): the targets that blend layers
    /// ([`crate::Caps::surface_layers`]) intern it by value (the same set,
    /// the same id) and never forget it, so a game may ask every frame or
    /// keep the id. The others return [`crate::LayersId::NONE`]: their draws
    /// stay as they were, byte for byte.
    fn surface_layers(&mut self, _set: &crate::layers::SurfaceLayers) -> crate::layers::LayersId {
        crate::layers::LayersId::NONE
    }

    /// The id of a stylized liquid for [`ModelParams::layers`]
    /// ([`crate::liquid`], ADR 0073), interned by value as
    /// [`surface_layers`](Self::surface_layers) are. A target that draws no
    /// liquid returns [`crate::LayersId::NONE`];
    /// [`crate::LiquidSurface::over`] then gives the draw its mean color.
    fn liquid(&mut self, _liquid: &crate::liquid::Liquid) -> crate::layers::LayersId {
        crate::layers::LayersId::NONE
    }

    /// The id of a stylized toon surface (bands of light and/or inverted-hull
    /// outline, [`crate::toon`], issue #400, ADR 0115) for
    /// [`ModelParams::layers`], interned by value. Targets where
    /// [`Caps::toon`] is false (consoles and console simulation profiles)
    /// return [`crate::LayersId::NONE`], leaving the draw plain.
    fn toon(&mut self, _surface: &crate::toon::ToonSurface) -> crate::layers::LayersId {
        crate::layers::LayersId::NONE
    }

    /// The id of a surface with maps for [`ModelParams::layers`]
    /// ([`crate::surface_set`], issue #365, ADR 0121), interned by value as
    /// [`surface_layers`](Self::surface_layers) are: a surface of layers
    /// alone gets those layers' id. Targets where [`Caps::surface_maps`] is
    /// false hand out its layers' id, or [`crate::LayersId::NONE`]: the draw
    /// shows its texture. [`crate::Surface::over`] asks and fills the draw.
    /// Calling it when a level loads lets a warm-up
    /// ([`precompile`](Self::precompile)) asked before build what the
    /// surface alone needs (a parallax that writes depth) ahead of its first
    /// frame.
    fn surface(&mut self, _surface: &crate::surface_set::Surface) -> crate::layers::LayersId {
        crate::layers::LayersId::NONE
    }

    /// Screen-space ambient occlusion for this frame ([`crate::ao`]): on
    /// the [`crate::AoTier::ScreenSpace`] tier (PC native) the 3D drawn
    /// before the frame's last 3D draw is darkened in creases and where
    /// models meet; 2D drawn after it is not. Baked-tier targets (the
    /// consoles) ignore it: their occlusion is baked into vertex colors.
    /// `None` turns it off. **Cleared at `begin_frame`**, like the local
    /// lights: set it every frame.
    fn set_ambient_occlusion(&mut self, _ao: Option<&crate::ao::AmbientOcclusion>) {}

    /// Post-processing for this frame ([`crate::post`], issue #64): on the
    /// [`crate::post::PostTier::Full`] tier (PC native, the Web) the 3D
    /// draws into an HDR target, and exposure, the tonemap, bloom, the
    /// grading LUT, vignette and grain run after the frame's last 3D draw;
    /// 2D drawn after it (the HUD) is untouched. The PC's console profiles
    /// grade with the LUT alone (the preview of the console bake); the
    /// consoles ignore it (their grading is baked, their bloom is
    /// [`crate::post::Glow`]). `None` turns it off. **Cleared at
    /// `begin_frame`**, like the AO: set it every frame.
    fn set_post(&mut self, _post: Option<&crate::post::PostSettings>) {}

    /// A radial speed blur for this frame ([`crate::post::SpeedBlur`]): on
    /// the [`crate::post::PostTier::Full`] tier the 3D outside its inner
    /// radius streaks toward its center, in the post stack's composite (a
    /// frame without [`Renderer::set_post`] runs the stack with
    /// [`crate::post::PostSettings::DEFAULT`]); 2D drawn after the frame's
    /// last 3D draw is untouched. The quality preset's post level `off`
    /// drops it, like the vignette. Baked-tier targets (the consoles, the
    /// PC's console profiles) ignore it. `None` or a strength of 0 turns
    /// it off: nothing runs and the frame is the one without the call,
    /// byte for byte. **Cleared at `begin_frame`**: set it every frame,
    /// with the strength the game's speed gives.
    fn set_speed_blur(&mut self, _blur: Option<&crate::post::SpeedBlur>) {}

    /// Light this frame's next 3D draws per pixel in linear light
    /// ([`crate::lit::LinearLight`], issue #185, ADR 0067) where
    /// [`Caps::linear_light`] is true (PC native, the Web): an HDR sun,
    /// a three-color or harmonic ambient, and mapped shadows that remove
    /// the sun's part alone. The direction and the fog stay
    /// [`set_light`](Self::set_light)'s and the lamps
    /// [`set_local_lights`](Self::set_local_lights)'. Unlit draws, water
    /// and billboards keep their colors. `None`, or never called: the frame
    /// as always. Cleared at [`begin_frame`](Self::begin_frame). The
    /// consoles and the PC's console profiles ignore it and draw
    /// [`Light`](crate::Light).
    ///
    /// **It is the whole frame's**: call it before the first draw and keep
    /// one on to the end (its values may change between draws). The frame's
    /// shadow map then belongs to it, and a draw lit by
    /// [`Light`](crate::Light) in the same frame has no mapped shadow (a
    /// debug build says so). A frame holds 320 lighting states (camera,
    /// light, linear light, lamps, wetness); a draw past them is lit by
    /// [`Light`](crate::Light), without shadow, and counted.
    fn set_linear_light(&mut self, _light: Option<&crate::lit::LinearLight>) {}

    /// Hand over a sky for this frame's linear lights to mirror
    /// ([`crate::lit::SkyTable`], issue #299, ADR 0089): put the answer in
    /// [`LinearLight::sky_table`](crate::lit::LinearLight::sky_table),
    /// beside a reflection with a strength. Push it every frame, after
    /// [`begin_frame`](Self::begin_frame): only a table that changed is sent
    /// to the GPU, so one may also change every frame.
    ///
    /// A frame holds [`SkyId::MAX`](crate::lit::SkyId::MAX) different ones.
    /// Past them, and where [`Caps::linear_light`] is false,
    /// [`SkyId::NONE`](crate::lit::SkyId::NONE): the light then mirrors its
    /// reflection's three colors, so give those too. Bake only where the cap
    /// is true ([`SkyTable::bake`](crate::lit::SkyTable::bake) is slow, and
    /// nothing else reads a table).
    fn push_sky(&mut self, _table: &crate::lit::SkyTable) -> crate::lit::SkyId {
        crate::lit::SkyId::NONE
    }

    /// Whether the next translucent draws (blended, additive, multiplying)
    /// receive shadows under a [linear light](Self::set_linear_light), as
    /// opaque ones do: the sun's map and the marked lamps'
    /// ([`set_light_shadows`](Self::set_light_shadows)) take their part of
    /// the light away (issue #299, ADR 0089). A
    /// [`NO_SHADOW_RECEIVE`](crate::DrawFlags::NO_SHADOW_RECEIVE) draw still
    /// receives none, and no translucent draw is written to a map. The
    /// shadow under it is drawn too: a pane shows both.
    ///
    /// `false` by default and at every [`begin_frame`](Self::begin_frame);
    /// call it around the draws that want it. Does not end the 3D batch.
    /// Ignored where [`Caps::linear_light`] is false, by draws the linear
    /// light doesn't light (unlit ones, water, billboards), and in a render
    /// target.
    fn set_translucent_shadows(&mut self, _on: bool) {}

    /// Blend the next translucent draws in linear light
    /// ([`crate::lit::LinearBlend`], issue #238, ADR 0068) where
    /// [`Caps::linear_blend`] is true (PC native, the Web): the 3D, the 2D
    /// layer and the text, each on its own. It applies from the call on, in
    /// a render target as on the screen, and may change between draws; each
    /// change between the two spaces splits the render pass, so group the
    /// draws of one (with a post stack, `scene` asked for anywhere on the
    /// screen is the whole 3D's: one pass, no split; a render target keeps
    /// its own if `scene` is turned off before
    /// [`end_target`](Self::end_target)). `None`, or never called: every
    /// draw mixes encoded values, as always, and the frame is the old one
    /// byte for byte.
    /// Independent of [`set_linear_light`](Self::set_linear_light).
    /// **Cleared at [`begin_frame`](Self::begin_frame)**. The consoles and
    /// the PC's console profiles ignore it.
    fn set_linear_blend(&mut self, _blend: Option<&crate::lit::LinearBlend>) {}

    /// The air for this frame ([`crate::atmosphere::Atmosphere`], ADR
    /// 0048): where [`Caps::atmosphere`] is true (PC native, the Web) a
    /// full-screen pass after the frame's last 3D draw (AO and the shadow
    /// map included) and before the post stack fades the 3D into a height
    /// fog that warms toward the sun, gives the sky a halo around it and,
    /// with [`crate::atmosphere::Atmosphere::shafts`], adds sun shafts. It
    /// reads the camera and the light the frame ends with: the sun is
    /// toward `−Light::dir`. 2D drawn after the frame's last 3D draw (the
    /// HUD) is untouched; translucent draws, which write no depth, take
    /// the fog of what is behind them. The consoles and the PC's console
    /// profiles ignore it (their air is [`crate::render3d::Fog`]). `None`,
    /// or air with neither fog nor shafts, turns it off: nothing runs and
    /// the frame is the one without the call, byte for byte. **Cleared at
    /// `begin_frame`**: set it every frame.
    fn set_atmosphere(&mut self, _atmosphere: Option<&crate::atmosphere::Atmosphere>) {}

    /// Shadows for this frame ([`crate::shadow`], ADR 0025): the draws
    /// whose [`ModelParams::shadow`] casts one get it at the tier
    /// [`Caps::shadow_tier`] gives (capped by `tier_max` and, on the PC, the
    /// quality preset). `None` turns them off. **Cleared at
    /// `begin_frame`**, like the local lights: set it every frame, before
    /// the draws that cast.
    fn set_shadows(&mut self, _shadows: Option<&crate::shadow::ShadowSettings>) {}

    /// Local lights that cast shadows this frame
    /// ([`crate::LightShadow`], issue #265, ADR 0084): the first
    /// [`Caps::max_shadowed_lights`] of them that would show, under
    /// [`set_linear_light`](Self::set_linear_light). Each names a light of
    /// [`set_local_lights`](Self::set_local_lights) by its place, reach and
    /// kind, and has its own strength, bias and softness. The casters are
    /// the sun's: the draws whose [`ModelParams::shadow`] is a mesh (or
    /// `Auto`), with or without [`set_shadows`](Self::set_shadows). A map is
    /// kept from frame to frame and drawn again only where a light or a
    /// caster in its reach changed. **Cleared at `begin_frame`**: set it
    /// every frame, before the draws that cast. An empty list, or never
    /// called: the frame as always. Ignored where the caps say 0.
    fn set_light_shadows(&mut self, _shadows: &[crate::LightShadow]) {}

    /// The surfaces blob and planar shadows land on this frame (the first
    /// [`crate::shadow::MAX_SHADOW_PLANES`]): each caster's goes onto the
    /// receiver under it, cut to its rectangle. The Map tier shades every
    /// surface and ignores them. **Cleared at `begin_frame`**; set them
    /// before the draws that cast.
    fn set_shadow_receivers(&mut self, _receivers: &[crate::shadow::ShadowPlane]) {}

    /// Stereoscopic 3D for this frame ([`crate::stereo`], issue #63): on a
    /// target with a stereo screen ([`Caps::stereo`]: the 3DS top screen,
    /// the PC's 3DS profile as a preview) the top screen is drawn once per
    /// eye while the 3D slider is up. `None` (or `enabled: false`) is one
    /// picture. **Cleared at `begin_frame`**, like the shadows: call it
    /// every frame **before the first top-screen draw** (a later call keeps
    /// the frame mono, [`crate::stereo::StereoMono::Late`]). A no-op on
    /// every other target (N64, PC native, the Web).
    fn set_stereo(&mut self, _stereo: Option<&crate::stereo::StereoSettings>) {}

    /// The eye being drawn. Games draw a frame once (the backend replays it
    /// per eye), so game code always sees [`crate::stereo::Eye::Mono`];
    /// a backend's own code sees `Left` / `Right` while it replays.
    fn stereo_eye(&self) -> crate::stereo::Eye {
        crate::stereo::Eye::Mono
    }

    /// The screen-plane depth of the 2D drawn next (`draw_sprite`,
    /// `fill_rect`, `draw_text`; persists until changed, reset to the
    /// screen's plane at `begin_frame`): a HUD that floats over the scene
    /// in stereo ([`crate::stereo::LayerDepth`]). A no-op without stereo.
    fn set_layer_depth(&mut self, _depth: crate::stereo::LayerDepth) {}

    /// The multiplier of LOD start distances this renderer draws with
    /// ([`crate::QualitySettings::lod_bias`]): `draw_nodes_in` and
    /// `EntityStore::draw_in` pick their levels with it; code that picks
    /// levels itself passes it to `lod_from_biased`. The PC and the Web
    /// report the quality preset's; 1.0 everywhere else (consoles and the
    /// PC's console profiles: content is authored per console).
    fn lod_bias(&self) -> f32 {
        1.0
    }

    /// The picture this renderer draws beside the nominal one the distances of
    /// `lod: Auto` are worked out for ([`crate::scene::lod_view`] of its 3D
    /// lines and its camera's field of view): a level that is a pixel off there
    /// is a pixel off here. Read it after `set_camera`. 1.0 by default.
    fn lod_view(&self) -> f32 {
        1.0
    }

    /// The next 3D draws are one of the two levels a change of detail dissolves
    /// between (ADR 0132): part of their pixels, the other level's the rest,
    /// also in the shadow maps. `None`, the default (**cleared at
    /// [`begin_frame`](Self::begin_frame)**), draws whole. Returns whether this
    /// target fades at all: the PC's native profile and the Web. The consoles
    /// and the PC's console profiles switch hard.
    fn set_lod_fade(&mut self, _fade: Option<LodFade>) -> bool {
        false
    }

    /// What [`TexFilter::Default`] means for the next 3D draws (persists,
    /// like `set_light`): toggle the whole game between crisp and smooth
    /// textures. `TexFilter::Default` restores the target's own default.
    fn set_texture_filter(&mut self, _filter: TexFilter) {}

    /// Per-draw alpha cutoff for subsequent opaque textured 3D draws (models,
    /// instances, dynamic meshes and shadow-map casters; issue #222, ADR
    /// 0085).
    ///
    /// - `None` (the default, **cleared at [`begin_frame`](Self::begin_frame)**):
    ///   existing behavior — only cutout-mask textures discard below 0.5,
    ///   and smooth-alpha textures blend.
    /// - `Some(c)` (clamped to `0.0..=1.0`, `NaN` → `0.5`): opaque textured
    ///   draws discard fragments with alpha below `c` and write depth, even
    ///   when the texture has smooth alpha; their casters on the shadow maps
    ///   (the sun's and the marked lamps', [`set_light_shadows`](
    ///   Self::set_light_shadows)) discard with the same threshold so holes
    ///   match in the shadow.
    ///
    /// Does not end the 3D batch. Where [`Caps::draw_modes`] is true (PC
    /// native and the Web); the consoles and their PC profiles ignore it.
    fn set_alpha_cutoff(&mut self, _cutoff: Option<f32>) {}

    /// Draw the next draws of the mask's model with a painted instance's
    /// surfaces (a `TPNM` blob the host uploaded, issue #372, ADR 0128),
    /// until `None`. An id nobody uploaded draws the model as it is. PC and
    /// Web only: a console's painted instance is a model of its own.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    fn set_draw_mask(&mut self, _mask: Option<u32>) {}

    /// Draw only back faces (`only == true`) for subsequent single-sided 3D
    /// draws (`ModelParams::double_sided == false`), used for inverted-hull
    /// outlines (issue #222, ADR 0085). Composes with mirrored matrices
    /// (`Caps::any_scale`): a mirrored model with `back_faces == true` still
    /// draws its real back faces. `double_sided: true` still draws both
    /// sides.
    ///
    /// **Cleared at [`begin_frame`](Self::begin_frame)** (`false`). Does not
    /// end the 3D batch. Where [`Caps::draw_modes`] is true (PC native and
    /// the Web); the consoles and their PC profiles ignore it.
    fn set_back_faces(&mut self, _only: bool) {}

    /// The water clock and ripples for this frame's
    /// [`water`](ModelParams::water) draws ([`crate::water`]): `time` in
    /// seconds drives the swell and the flowing layers, and the first
    /// [`Caps::max_ripples`] live `ripples` push the surfaces they reach.
    /// **Cleared at `begin_frame`** (time 0, no ripples), like the local
    /// lights: set it every frame, before the water draws.
    fn set_water(&mut self, _time: f32, _ripples: &[crate::water::Ripple]) {}

    /// The height, in world units, below which this frame's surfaces that
    /// [`wet`](crate::SurfaceLayers::wets) darken and shine: a tide against
    /// masonry. `None` is no water. **Cleared at `begin_frame`**; set it every
    /// frame, before those draws. Only the targets with surface maps show it.
    fn set_waterline(&mut self, _line: Option<f32>) {}

    /// The wind of this frame ([`crate::wind`], issue #374): `time` in
    /// seconds moves its gusts. Draws move only by what
    /// [`set_sway`](Self::set_sway) gives them. **Cleared at `begin_frame`**
    /// (`None`: no wind), like the water. Where [`Caps::wind_sway`] is true
    /// (PC native and the Web); elsewhere plants stand still.
    fn set_wind(&mut self, _time: f32, _wind: Option<&crate::wind::Wind>) {}

    /// The step the size of a plant that casts shadows moves in
    /// ([`Foliage::draw`](crate::foliage::Foliage::draw)): with the sun's map
    /// in cascades (ADR 0135), a size that changed at every step of the camera
    /// would redraw the maps. 0 (no steps) elsewhere. Read after
    /// [`set_shadows`](Self::set_shadows).
    fn plant_size_step(&self) -> f32 {
        0.0
    }

    /// How much the following 3D draws move with the wind of
    /// [`set_wind`](Self::set_wind): 0 (the default) not at all, 1 fully, in
    /// steps of 1/15 ([`crate::wind::sway_steps`]). The draw's root is its
    /// matrix's translation, and shadows move with it. Skinned meshes and
    /// water stand. **Cleared at `begin_frame`** (0). Does not end the 3D
    /// batch.
    fn set_sway(&mut self, _response: f32) {}

    /// Draw a 3D model (vertex-lit, engine-side T&L — see `render3d`).
    ///
    /// Models drawn back-to-back form a batch: the backend depth-sorts all
    /// triangles of the batch together (painter across meshes) and flushes
    /// it when a sprite is drawn, the camera changes or the frame ends.
    fn draw_model(
        &mut self,
        model: ModelId,
        transform: &Transform3,
        material: Material,
        params: &ModelParams,
    );

    /// Draw a 3D model with an arbitrary model matrix — what hierarchies
    /// (prefab parts, attached props) need, since composed transforms are
    /// not always expressible as one [`Transform3`]. Backends override this
    /// with the exact path; the default decomposes the matrix (exact for
    /// rotation + scale, approximate only for sheared matrices).
    fn draw_model_matrix(
        &mut self,
        model: ModelId,
        matrix: &Mat34,
        material: Material,
        params: &ModelParams,
    ) {
        let (rotation, scale, position) = matrix.decompose();
        self.draw_model(
            model,
            &Transform3 {
                position,
                rotation,
                scale,
            },
            material,
            params,
        );
    }

    /// Draw a model one submesh at a time, each with its own surface
    /// (issue #177, ADR 0059): submesh `i` is drawn with `surfaces[i]` over
    /// `params`. One [`draw_model_matrix`](Self::draw_model_matrix) per
    /// entry, so a backend with ranges draws one batch per submesh and a
    /// backend without them (a model with no `SUBM` section) draws entry 0
    /// as the whole model and the others as nothing. Give one entry per
    /// submesh: a submesh without one is not drawn, and an entry without a
    /// submesh draws nothing. With no entries this is one plain draw. A
    /// backend needs no code for this: it honors [`ModelParams::submesh`].
    fn draw_model_submeshes(
        &mut self,
        model: ModelId,
        matrix: &Mat34,
        material: Material,
        params: &ModelParams,
        surfaces: &[SubmeshSurface],
    ) {
        if surfaces.is_empty() {
            self.draw_model_matrix(model, matrix, material, params);
            return;
        }
        for (i, s) in surfaces.iter().enumerate() {
            let mut p = s.over(params).only_submesh(i);
            if i > 0 {
                // The shadow is the whole model's: cast by the first draw only.
                p.shadow = crate::shadow::ShadowCast::None;
            }
            self.draw_model_matrix(model, matrix, material, &p);
        }
    }

    /// Draw many copies of one model in one call ([`Instance`]: a matrix,
    /// a tint and a palette per copy), as [`Material::VertexLit`]. Same
    /// pixels as one [`draw_model_matrix`](Self::draw_model_matrix) per
    /// copy, in order, with [`Instance::params`] — which is the default
    /// implementation, so every backend draws instances; a backend with
    /// hardware instancing (the PC's GPU path, issue #51) changes the cost,
    /// never the picture. The copies join the current model batch like
    /// separate draws.
    fn draw_model_instances(
        &mut self,
        model: ModelId,
        instances: &[Instance],
        params: &ModelParams,
    ) {
        self.draw_model_instances_with(model, instances, &[], params);
    }

    /// [`draw_model_instances`](Self::draw_model_instances) with a palette
    /// table: a copy whose [`Instance::palette_index`] is `k` ≥ 1 draws
    /// with `palettes[k - 1]` (one crowd, a few kits). Backends override
    /// this one, not `draw_model_instances`.
    fn draw_model_instances_with(
        &mut self,
        model: ModelId,
        instances: &[Instance],
        palettes: &[Palette],
        params: &ModelParams,
    ) {
        for i in instances {
            let p = i.params(params, palettes);
            self.draw_model_matrix(model, &i.matrix, Material::VertexLit, &p);
        }
    }

    /// Draw a mesh the game wrote this frame ([`crate::dynamic_mesh`]):
    /// its vertices (position, normal, color with alpha, UVs) and
    /// triangles, placed by `matrix`, with `params` as for a model
    /// ([`ModelParams::anim`] is ignored: a dynamic mesh has no skeleton).
    /// The same pixels as [`draw_model_matrix`](Self::draw_model_matrix) of
    /// a baked model with these vertices: backends draw it through the
    /// model path (translucent, water, lit, shadows). The data is read
    /// during the call; the game may reuse its buffers right after. A mesh
    /// that stays the same from frame to frame says so
    /// ([`crate::DynamicMesh::kept`]) and is sent once.
    ///
    /// A target draws up to [`Caps::max_dynamic_vertices`] vertices per
    /// mesh, 0 meaning none: the consoles, for now, where this default
    /// draws nothing. A mesh that fails [`crate::DynamicMesh::check`] draws
    /// nothing either; a backend that draws them counts both cases in
    /// [`FrameStats::dynamic_rejected`].
    fn draw_mesh(
        &mut self,
        _mesh: &crate::dynamic_mesh::DynamicMesh<'_>,
        _matrix: &Mat34,
        _params: &ModelParams,
    ) {
    }

    /// Ask for `meshes` [`draw_mesh`](Self::draw_mesh) calls a frame, from
    /// the next call on, until it is set again (issue #222, ADR 0082).
    /// Returns what the target grants: at most
    /// [`crate::dynamic_mesh::MAX_MESHES_PER_FRAME`], 0 where it draws none
    /// (the consoles). Unasked, the PC and the Web draw
    /// [`crate::dynamic_mesh::DEFAULT_MESHES_PER_FRAME`]. Each mesh of the
    /// fullest frame keeps its buffers.
    fn set_dynamic_mesh_limit(&mut self, _meshes: u32) -> u32 {
        0
    }

    /// The [`draw_mesh`](Self::draw_mesh) calls of this frame (the last one,
    /// before [`begin_frame`](Self::begin_frame)) that drew nothing, in
    /// order, and why: at most [`crate::dynamic_mesh::MAX_DROPS_LISTED`];
    /// [`FrameStats::dynamic_rejected`] counts them all.
    fn dropped_meshes(&self) -> &[crate::dynamic_mesh::DroppedMesh] {
        &[]
    }

    fn end_frame(&mut self);

    /// Send the next draws (2D and 3D) into `target`'s texture, cleared to
    /// `clear` (its alpha ignored), until [`end_target`](Self::end_target):
    /// `true` when they go there ([`crate::target`]). `false` means skip
    /// them and fall back: the target draws into no texture
    /// ([`Caps::max_target_texels`] 0: the consoles for now, where this
    /// default answers), `target` doesn't
    /// [`fit`](crate::RenderTarget::fits), the frame drew
    /// [`Caps::max_targets`] already, another target is open, or the frame
    /// drew on the screen already (targets come first; PC strict mode
    /// panics). 3D in a target projects to its size: set its camera first,
    /// and the screen's again after `end_target`.
    fn begin_target(&mut self, _target: &crate::target::RenderTarget, _clear: Color) -> bool {
        false
    }

    /// Render the draws since [`begin_target`](Self::begin_target) into its
    /// texture: later draws that sample the target's sprite show them. A
    /// no-op without an open target; `end_frame` ends one left open.
    fn end_target(&mut self) {}

    /// Send `model`'s vertices to the GPU now instead of with its first draw
    /// ([`preload_model`], which a game calls: it compiles everywhere).
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    fn preload_model(&mut self, _model: ModelId) {}

    /// Which level of a LOD chain the draws that follow are, for
    /// [`crate::DebugView::Lod`] (issue #362, ADR 0119). Whoever walks a
    /// scene says it before a draw and says [`BASE`](crate::LodTag::BASE)
    /// after it; `begin_frame` forgets it. Ignored unless that view is on,
    /// and not compiled for the consoles.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    fn set_draw_lod(&mut self, _lod: crate::LodTag) {}

    /// Give `sprite` the pixels of `image`: a texture the game makes while
    /// it runs ([`crate::runtime_texture`], issue #222, ADR 0086). It then
    /// goes wherever a [`SpriteId`] does, in 2D and 3D. The first write
    /// creates it; another size replaces it.
    ///
    /// **Call it every frame, before the draws.** With the `version` the
    /// texture already has, at the same size, the pixels aren't read and
    /// nothing is uploaded ([`FrameStats::texture_upload_bytes`]): change
    /// the number when they change. One written this frame shows this frame.
    ///
    /// A refusal says why and leaves the texture as it was. Up to
    /// [`Caps::max_runtime_textures`] are held at a time, of
    /// [`Caps::max_runtime_texels`] in all: 0 on the consoles, where this
    /// default refuses. The pixels are read during the call.
    fn write_texture(
        &mut self,
        _sprite: SpriteId,
        _image: &crate::runtime_texture::TextureImage<'_>,
        _version: u64,
    ) -> Result<crate::runtime_texture::TextureWrite, crate::runtime_texture::TextureRefused> {
        Err(crate::runtime_texture::TextureRefused::Unsupported)
    }

    /// Free a texture of [`write_texture`](Self::write_texture) once the
    /// frame is drawn: draws of this frame, before or after the call, still
    /// show it, and its room under the ceilings comes back with the next
    /// one. Writing it again in the same frame keeps it. `false` when there
    /// is none (a baked sprite is not the game's to free).
    fn destroy_texture(&mut self, _sprite: SpriteId) -> bool {
        false
    }

    /// The version `sprite` holds, when it is a texture of
    /// [`write_texture`](Self::write_texture): for a game whose pixels cost
    /// something to make. `None` after a destroy, and on a renderer that was
    /// made anew.
    fn texture_version(&self, _sprite: SpriteId) -> Option<u64> {
        None
    }

    /// Draw `sprite` as a camera-facing quad at world position `pos` (its
    /// center) — z-tested and fogged like the 3D around it, batched with
    /// the current model batch. The texture is clamped (not tiled) and must
    /// fit texture memory as a whole (N64 TMEM: 4 KB); use `region` for
    /// flipbook frames of a small atlas. Unknown sprites draw nothing.
    fn draw_billboard(&mut self, _sprite: SpriteId, _pos: Vec3, _params: &BillboardParams) {}

    /// Fill a rectangle (screen pixels, top-left origin) with a solid
    /// color; alpha < 255 blends. A 2D draw like `draw_sprite` (it flushes
    /// the model batch), but with no texture: interface panels, bars and
    /// highlights without a texture upload per rectangle (on the N64 a
    /// sprite blit loads TMEM every time). Every backend implements it; the
    /// default draws nothing.
    fn fill_rect(&mut self, _rect: Rect, _color: Color) {}

    /// Draw `text` with a baked bitmap font, its top-left corner at `pos`
    /// (alignment shifts each line around `pos.x`). `\n` starts a new line.
    /// Built on sprite regions, so it costs one sprite draw per glyph.
    /// Unknown fonts draw nothing.
    fn draw_text(&mut self, _font: FontId, _pos: Vec2, _text: &str, _params: &TextParams) {}

    /// Size in pixels `text` would cover at `scale` (zero for unknown fonts).
    fn measure_text(&self, _font: FontId, _text: &str, _scale: f32) -> Vec2 {
        Vec2::ZERO
    }

    /// Hand `emit` every glyph [`draw_text`](Self::draw_text) would draw, in
    /// string order, where it would draw it ([`PlacedGlyph`]): for a game
    /// that keeps them (in its own array) or places its own art by them.
    /// Nothing is drawn or allocated. No glyphs for an unknown font, nor
    /// without [`Caps::text_effects`] (the consoles).
    fn text_glyphs(
        &self,
        _font: FontId,
        _pos: Vec2,
        _text: &str,
        _params: &TextParams,
        _emit: &mut dyn FnMut(&PlacedGlyph),
    ) {
    }

    /// [`draw_text`](Self::draw_text) with the whole block turned and
    /// outlined ([`TextFx`]) and each glyph moved, turned and scaled by
    /// `glyph`'s answer ([`GlyphPose`]). With an outline, `glyph` is asked
    /// once per copy (nine times a glyph), so it must answer by the glyph
    /// alone. [`TextFx::DEFAULT`] with [`GlyphPose::IDENTITY`] draws exactly
    /// what `draw_text` draws. Without [`Caps::text_effects`] (the consoles,
    /// the default) `fx` and `glyph` are ignored: the plain text is drawn.
    fn draw_text_fx(
        &mut self,
        font: FontId,
        pos: Vec2,
        text: &str,
        params: &TextParams,
        _fx: &TextFx,
        _glyph: &mut dyn FnMut(&PlacedGlyph) -> GlyphPose,
    ) {
        self.draw_text(font, pos, text, params);
    }

    /// Clip the 2D draws that follow ([`draw_sprite`](Self::draw_sprite),
    /// [`draw_text`](Self::draw_text), [`draw_text_fx`](Self::draw_text_fx),
    /// [`fill_rect`](Self::fill_rect) and
    /// [`draw_triangles_2d`](Self::draw_triangles_2d)) to `rect`, in screen
    /// pixels like their positions; `None` lifts it. A rectangle with no
    /// area (or off the screen) draws nothing. 3D (models, billboards,
    /// meshes) is not clipped.
    ///
    /// It **replaces** the current rectangle, it does not stack. To nest,
    /// intersect with the outer one and put that back afterwards:
    ///
    /// ```
    /// # use trino_core::{Rect, Renderer};
    /// # fn panel(r: &mut dyn Renderer, inner: Rect) {
    /// let outer = r.scissor();
    /// r.set_scissor(Some(outer.map_or(inner, |o| o.intersection(&inner))));
    /// // ... the panel's draws ...
    /// r.set_scissor(outer);
    /// # }
    /// ```
    ///
    /// Cleared by `begin_frame`, `begin_target`, `end_target` and a switch
    /// of screen. Ignored without [`Caps::scissor`] (the consoles, the
    /// default): the draws that follow are not clipped.
    fn set_scissor(&mut self, _rect: Option<Rect>) {}

    /// The rectangle [`set_scissor`](Self::set_scissor) holds (`None` also
    /// where it is ignored).
    fn scissor(&self) -> Option<Rect> {
        None
    }

    /// Draw a list of screen-space triangles (each three `vertices`; one or
    /// two left over are ignored) with a color per vertex, over `texture`
    /// when given. A 2D draw like `draw_sprite`: painted in submission
    /// order, blended by alpha, no depth, clipped by the
    /// [scissor](Self::set_scissor); either winding draws. Texture edges
    /// clamp. An unknown texture draws nothing. For shapes rectangles and
    /// sprites can't make: slanted panels, speech balloons, gauges. The
    /// flash monitor watches untextured ones as it does `fill_rect`. Draws
    /// nothing without [`Caps::triangles_2d`] (the consoles, the default).
    fn draw_triangles_2d(&mut self, _texture: Option<SpriteId>, _vertices: &[Vertex2d]) {}

    /// Counters of the last finished frame (see [`FrameStats`]).
    fn stats(&self) -> FrameStats {
        FrameStats::default()
    }

    /// The second screen's size (3DS: the 320×240 touch screen; the PC's
    /// 3DS profile simulates it), or `None` with one screen. The same as
    /// [`screen_size(Screen::Bottom)`](Self::screen_size).
    fn second_screen(&self) -> Option<Vec2> {
        None
    }

    /// The low-level form of [`on_screen`](Self::on_screen): `0` = the
    /// main screen, `1` = the [`second_screen`](Self::second_screen).
    /// Every draw (2D and 3D) goes to the current screen, projected and
    /// clipped to it. Starts at `0` each frame; the main screen comes
    /// first, then the second, once per frame — switching back to `0`
    /// after `1` is ignored on every backend. A no-op on single-screen
    /// targets (draws stay on the main screen: check
    /// [`on_screen`](Self::on_screen)'s result).
    ///
    /// A two-screen backend overrides `set_screen`, [`screen`](Self::screen)
    /// and [`second_screen`](Self::second_screen) together: the provided
    /// `on_screen` reads `screen()` to tell whether the switch happened.
    fn set_screen(&mut self, _screen: u8) {}

    /// Where draws go now (see [`set_screen`](Self::set_screen)). The
    /// default is [`Screen::Top`], right for single-screen targets only: a
    /// backend that overrides `set_screen` must override this too, or
    /// `on_screen(Screen::Bottom)` reports `false` while its draws go to the
    /// bottom.
    fn screen(&self) -> Screen {
        Screen::Top
    }

    /// Send the next draws (2D and 3D) to `screen`; `true` when they now go
    /// there. `false` means skip them: `screen` does not exist on this
    /// target (single-screen targets collapse to the main screen), or it
    /// is [`Screen::Top`] after the frame already moved to the bottom.
    /// The camera persists across the switch; a 3D draw on the bottom
    /// projects to the bottom's size, so set a camera meant for it.
    fn on_screen(&mut self, screen: Screen) -> bool {
        self.set_screen(screen.index());
        self.screen() == screen
    }

    /// `screen`'s size in pixels, or `None` if this target lacks it. The
    /// top is the picture the game renders at (the default reads it from
    /// [`caps`](Self::caps); backends with a resizable picture override).
    fn screen_size(&self, screen: Screen) -> Option<Vec2> {
        match screen {
            Screen::Top => {
                let caps = self.caps();
                Some(Vec2::new(
                    caps.screen_width as f32,
                    caps.screen_height as f32,
                ))
            }
            Screen::Bottom => self.second_screen(),
        }
    }

    /// Pixels of `screen` a UI keeps clear at each edge ([`crate::ui`]):
    /// the main screen's [`Caps::safe_area`] (the N64's TV overscan) by
    /// default, nothing on the bottom screen. The Web reports the page's
    /// insets (a phone's notch, `env(safe-area-inset-*)`).
    fn safe_area(&self, screen: Screen) -> crate::ui::Insets {
        match screen {
            Screen::Top => {
                let (x, y) = self.caps().safe_area;
                crate::ui::Insets::symmetric(x as u16, y as u16)
            }
            Screen::Bottom => crate::ui::Insets::ZERO,
        }
    }

    /// What a UI screen just cost ([`crate::ui::Ui::draw`] reports it):
    /// PC strict mode fails a screen past [`Caps::max_ui_nodes`] or
    /// [`Caps::max_ui_draws`] (the N64's budget on the N64 profile). A no-op
    /// on the consoles.
    fn ui_stats(&mut self, _stats: crate::ui::UiStats) {}

    /// Whether anything in the world box `min..max`, moved by the frame's
    /// wind, can show with the camera as set. A caller drops a whole group
    /// before it builds the group's draws (the patches of
    /// [`crate::foliage`]). A backend that cannot tell says `true`, as this
    /// default does.
    fn box_in_view(&self, min: Vec3, max: Vec3) -> bool {
        let _ = (min, max);
        true
    }

    /// Draw patches' plants of one species (`runs` share a model) from
    /// instances this renderer keeps, thinning them there
    /// ([`crate::foliage`], the sway set as for any draw). `false`, as
    /// here: nothing was drawn, and the caller sends them one by one.
    fn draw_plant_runs(&mut self, runs: &[crate::foliage::PlantRun<'_>]) -> bool {
        let _ = runs;
        false
    }

    /// Build ahead the pipelines this renderer would otherwise compile the
    /// first time a frame needs them (issue #101, [`crate::precompile`]):
    /// call it at a loading screen, at boot or after the options page
    /// changes a preset, then draw [`precompile_status`](Self::precompile_status)
    /// until it is done. A new request replaces an unfinished one's plan
    /// (finished work is kept). Nothing compiles at run time on the N64 and
    /// the 3DS (shaders are assembled by the build): they answer
    /// [`PrecompileStatus::DONE`](crate::PrecompileStatus::DONE).
    fn precompile(
        &mut self,
        _request: &crate::precompile::PrecompileRequest,
    ) -> crate::precompile::PrecompileStatus {
        crate::precompile::PrecompileStatus::DONE
    }

    /// Progress of the last [`precompile`](Self::precompile).
    fn precompile_status(&self) -> crate::precompile::PrecompileStatus {
        crate::precompile::PrecompileStatus::DONE
    }

    /// **Test hook** (slow, never per frame): color of the last finished
    /// frame at internal pixel `(x, y)`, or `None` if this backend cannot
    /// read back. Lets self-tests check rendering on the real targets (PC
    /// offscreen readback, N64 framebuffer, 3DS LCD framebuffer — on the
    /// 3DS draw the probed frame a few times: the LCD is double-buffered).
    fn read_pixel(&mut self, _x: u32, _y: u32) -> Option<Color> {
        None
    }

    /// **Test hook**, like [`read_pixel`](Self::read_pixel) (which reads
    /// the top screen) for either screen. `None` where the screen is
    /// missing or cannot be read back.
    fn read_screen_pixel(&mut self, screen: Screen, x: u32, y: u32) -> Option<Color> {
        match screen {
            Screen::Top => self.read_pixel(x, y),
            Screen::Bottom => None,
        }
    }

    /// **Test hook**, like [`read_pixel`](Self::read_pixel) for one eye of
    /// the last top-screen picture: `Mono` and `Left` read the top screen
    /// (a mono frame's only picture is the left eye's), `Right` the right
    /// eye's, `None` where the last frame had one picture or the target
    /// can't read it back.
    fn read_eye_pixel(&mut self, eye: crate::stereo::Eye, x: u32, y: u32) -> Option<Color> {
        match eye {
            crate::stereo::Eye::Right => None,
            _ => self.read_pixel(x, y),
        }
    }
}

/// The model-space joint matrices `r` draws `model` with for `anim`
/// ([`Renderer::pose_joints`], or the rest pose from the mesh when `anim` is
/// `None`): what [`Renderer::joint_world`] and [`Renderer::marker_world`]
/// pose from.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub(crate) fn posed_joints<R: Renderer + ?Sized>(
    r: &R,
    model: ModelId,
    anim: Option<AnimRef>,
    out: &mut [crate::math3d::Mat34],
) -> usize {
    match anim {
        Some(a) => r.pose_joints(model, &a, out),
        None => {
            let mut n = 0;
            r.inspect_model(model, &mut |m| n = m.pose_world(None, out));
            n
        }
    }
}
