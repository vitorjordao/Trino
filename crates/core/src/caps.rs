//! Per-console capability tables.
//!
//! The N64 is the design ceiling for the whole engine. `Caps` makes each
//! target's budget explicit so the PC backend can run in "strict mode" and
//! reject content that would not fit on a console — at development time,
//! with an actionable error, instead of at port time.
//!
//! Two consoles come in two hardware tiers ([`HwTier`], ADR 0020): an N64
//! with the Expansion Pak (8 MB of RDRAM instead of 4) and the New Nintendo
//! 3DS family (804 MHz with an L2 cache instead of 268 MHz, a second
//! application core). One ROM or app runs on both; the backend detects the
//! tier at boot and its renderer reports [`Caps::N64_EXPANDED`] or
//! [`Caps::N3DS_NEW`]. The base tables stay the design ceiling.

/// Which variant of its console a target is ([`Caps::hw_tier`],
/// [`crate::Platform::hw_tier`]). Detected at boot on the consoles, never
/// built in: content that wants more on the bigger variant says so as data
/// (the `n64_expanded` / `n3ds_new` keys of scenes, particle effects, LOD
/// starts and the manifest), and code can branch on it at update time.
///
/// | Target | `Base` | `Expanded` |
/// |---|---|---|
/// | N64 | 4 MB RDRAM | Expansion Pak: 8 MB |
/// | 3DS | 3DS / 2DS: 268 MHz, one application core | New 3DS / New 2DS XL: 804 MHz + 2 MB L2, a second application core |
/// | PC, Web | always (their scaling is quality presets, issue #55) | — |
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, PartialOrd, Ord)]
pub enum HwTier {
    #[default]
    Base,
    Expanded,
}

impl HwTier {
    pub const ALL: [HwTier; 2] = [HwTier::Base, HwTier::Expanded];

    /// `base` / `expanded` (boot log, `--json` output).
    pub const fn key(self) -> &'static str {
        match self {
            HwTier::Base => "base",
            HwTier::Expanded => "expanded",
        }
    }

    pub const fn is_expanded(self) -> bool {
        matches!(self, HwTier::Expanded)
    }
}

/// Which kind of target a [`Caps`] table describes (the PC's console
/// profiles report the console's): what UI screens' `visible_on` and
/// per-target tools key on.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default, PartialOrd, Ord)]
pub enum Family {
    #[default]
    Pc,
    N64,
    N3ds,
    Web,
}

impl Family {
    pub const ALL: [Family; 4] = [Family::Pc, Family::N64, Family::N3ds, Family::Web];

    /// `pc` / `n64` / `3ds` / `web` (CLI flags, `--json`).
    pub const fn key(self) -> &'static str {
        match self {
            Family::Pc => "pc",
            Family::N64 => "n64",
            Family::N3ds => "3ds",
            Family::Web => "web",
        }
    }

    /// The base console's (or host's) table.
    pub const fn caps(self) -> Caps {
        match self {
            Family::Pc => Caps::PC,
            Family::N64 => Caps::N64,
            Family::N3ds => Caps::N3DS,
            Family::Web => Caps::WEB,
        }
    }
}

/// Hardware budget of a target platform.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Caps {
    /// Internal render resolution (before any upscale on PC).
    pub screen_width: u16,
    pub screen_height: u16,
    /// Texture cache budget in bytes (N64 TMEM = 4096).
    pub texture_memory_bytes: u32,
    /// Largest texture dimension the hardware can address.
    pub max_texture_dim: u16,
    /// Soft budget used by strict mode to flag overdraw-heavy scenes.
    pub max_sprites_per_frame: u32,
    /// Rasterizer-side triangle cap (RDP / GPU), checked by strict mode. It
    /// is **not** the CPU T&L budget: on the N64 the time budget below binds
    /// far earlier.
    pub max_tris_per_frame: u32,
    /// Hard ceiling, in console microseconds, for one frame's 3D (T&L, sort
    /// and submit) as the calibrated cost model estimates it
    /// ([`crate::perf::N64_COST`]); strict mode panics above it. The N64's is
    /// 50 ms (20 fps). Tools warn earlier, at a 30 fps frame
    /// ([`crate::perf::FRAME_30FPS_US`]). `u32::MAX` = no time model for the
    /// target.
    pub max_3d_us_per_frame: u32,
    /// Output color depth in bits.
    pub color_depth_bits: u8,
    /// Save-data budget in bytes (`Platform::save_capacity`). The N64 value
    /// is a 16 Kbit cartridge EEPROM; design saves to fit it.
    pub save_bytes: u32,
    /// How local lights are evaluated ([`crate::light`], ADR 0010).
    pub light_tier: crate::light::LightTier,
    /// Most local lights a frame uses (the first ones given to
    /// `set_local_lights`). On the N64 every draw a light reaches leaves
    /// the RSP for the CPU T&L, so its cap is small.
    pub max_local_lights: u8,
    /// How ambient occlusion reaches the picture ([`crate::ao`], ADR
    /// 0014): a screen-space pass on the PC, baked vertex colors on the
    /// consoles.
    pub ao_tier: crate::ao::AoTier,
    /// How water surfaces are drawn ([`crate::water`], ADR 0015).
    pub water_tier: crate::water::WaterTier,
    /// Most ripples a frame's water evaluates (the first ones given to
    /// `set_water`): the 3DS vertex program holds 4 in its uniforms, and
    /// every target keeps the same cap so the surface moves alike. Strict
    /// mode panics on more.
    pub max_ripples: u8,
    /// Main memory a game can plan for, in bytes: the N64's RDRAM (4 MiB,
    /// 8 MiB with the Expansion Pak; code, framebuffers and the heap all
    /// come out of it), the 3DS's application memory region (64 MiB on
    /// every model for a `.3dsx`: the New 3DS's bigger regions need a title
    /// that asks for them). `u32::MAX` = no budget (PC, Web).
    pub ram_bytes: u32,
    /// CPU cores the game may use (the 3DS: application cores; the New
    /// 3DS adds one, `platform-3ds`'s worker runs there). `0` = the host's,
    /// not a budget (PC, Web).
    pub cpu_cores: u8,
    /// Main CPU clock in MHz (`0` = the host's).
    pub cpu_mhz: u16,
    /// Which variant of the console this table describes.
    pub hw_tier: HwTier,
    /// Advisory "more when the hardware allows" knobs, in percent of the
    /// base tier's: how many characters (`crowd`) and particles a game may
    /// afford ([`crowd_scale`](Self::crowd_scale),
    /// [`particle_scale`](Self::particle_scale)). Only CPU or GPU headroom
    /// raises them: the Expansion Pak adds memory, not speed, so the N64's
    /// stay at 100.
    pub crowd_percent: u16,
    pub particle_percent: u16,
    /// Main-thread time a frame may spend loading asset groups
    /// ([`crate::Platform::load_group`], issue #56), in µs: enough to keep a
    /// loading screen animating at the console's frame rate. On the 3DS the
    /// worker core's decoding is not counted, only what the main thread does
    /// (reading, uploading) or a job that ran inline.
    pub load_budget_us: u32,
    /// How shadows are drawn ([`crate::shadow`], ADR 0025): blobs on the
    /// N64, planar projections on the 3DS, a shadow map on the PC and the
    /// Web.
    pub shadow_tier: crate::shadow::ShadowTier,
    /// A stereoscopic screen ([`crate::stereo`], issue #63): the 3DS top
    /// screen draws one picture per eye while the 3D slider is up. False on
    /// the N64, the PC and the Web (the PC's 3DS profile previews it), and
    /// on an old 2DS or a New 2DS XL (the 3DS backend clears it at boot).
    pub stereo: bool,
    /// Foot IK runs by default ([`crate::anim::FootIk`], issue #65): the
    /// PC, the Web and the 3DS. Off on the N64 (two chains cost CPU T&L
    /// time per draw, `perf::N64_COST.us_per_ik_draw`): a game turns it on
    /// for one character with `FootIk::force`.
    pub anim_ik: bool,
    /// How a face shows ([`crate::anim::face`], issue #397): joints on the
    /// PC and the Web, drawings on the consoles.
    pub face_tier: crate::anim::face::FaceTier,
    /// What one pose may hold (issue #112, [`crate::anim::AnimLayers`]):
    /// layers with joint masks, and clip samples. The base N64 keeps #65's
    /// one layer of three clips; the Expansion Pak and the 3DS take two
    /// layers of six, the New 3DS, the PC and the Web all of it. A pose past
    /// it folds the same way on every target ([`crate::anim::AnimPose::fold`]).
    pub anim_layers: crate::anim::AnimLayers,
    /// How the finished 3D is post-processed ([`crate::post`], issue #64):
    /// the whole stack (HDR, tonemap, bloom, LUT, vignette, grain) on the PC
    /// and the Web, grading baked into colors and glow billboards on the
    /// consoles.
    pub post_tier: crate::post::PostTier,
    /// [`crate::ShadowCast::Mesh`] casters a frame projects below the
    /// Planar tier (the N64's: each is a CPU T&L draw); 255 = every one.
    pub max_planar_shadows: u8,
    /// The depth buffer's precision as the engine's z (`1 - NEAR/z`) sees
    /// it: fixed-point bits, and with `depth_mantissa` > 0 a compressed
    /// format whose step also shrinks toward the far plane (the RDP's
    /// 18-bit z: 11 mantissa bits after the leading ones). See
    /// [`depth_step`](Self::depth_step).
    pub depth_bits: u8,
    pub depth_mantissa: u8,
    /// The kind of target.
    pub family: Family,
    /// Pixels a UI keeps clear at the left/right and top/bottom of the main
    /// screen ([`crate::Renderer::safe_area`]): the N64's TV overscan
    /// (action-safe 5%). Zero on screens that show every pixel; the Web's
    /// come from the page (a phone's notch) at run time.
    pub safe_area: (u8, u8),
    /// Most UI nodes one screen lays out ([`crate::ui`]); strict mode fails
    /// a screen past it.
    pub max_ui_nodes: u16,
    /// Most 2D draws (fills, sprites, glyphs) one UI screen issues per
    /// frame; strict mode fails a screen past it.
    pub max_ui_draws: u16,
    /// Most triangles of mesh colliders a level holds (issue #66,
    /// `trino_core::physics::MeshCollider`): their RAM (about 20 bytes a
    /// triangle with the BVH) and the walk of a query. `cargo xtask physics
    /// check` and the editor's budget fail a scene past it.
    pub max_collision_tris: u32,
    /// Does a character body collide as a capsule on this tier? `false` on
    /// every tier (issue #115, ADR 0035 §11): the body is its box
    /// everywhere, because one game moving one way on the N64 and another
    /// on the PC would break cross-target replays and lockstep (#67) by
    /// construction. Capsules and spheres are exact in shape casts and
    /// overlaps on every tier.
    pub capsule_bodies: bool,
    /// Most vertices one [`crate::Renderer::draw_mesh`] draws (a mesh the
    /// game writes every frame, [`crate::dynamic_mesh`]); 0 = the target
    /// draws none. 65 536 on the PC and the Web; 0 on the consoles for now
    /// (and on the PC's console profiles, which draw what the consoles
    /// draw).
    pub max_dynamic_vertices: u32,
    /// Does a texture uploaded with a mipmap chain sample it (Bongo-Kart
    /// #178, [`crate::mip`])? The PC's native profile and the Web: 3D
    /// textures at a distance read the smaller level that fits the pixel.
    /// `false` on the consoles (one level in TMEM, one in the 3DS's
    /// linear memory) and the PC's console profiles, which sample level 0
    /// so they draw what the consoles draw.
    pub mipmaps: bool,
    /// Most pixels one [`crate::RenderTarget`] has (Bongo-Kart #184,
    /// [`crate::target`]); 0 = the target draws into no texture. 1024 ×
    /// 1024 on the PC and the Web; 0 on the consoles for now and on the
    /// PC's console profiles, which draw what the consoles draw.
    pub max_target_texels: u32,
    /// Most targets one frame draws (each is a render pass of its own).
    pub max_targets: u8,
    /// Most textures a game writes while it runs and holds at a time
    /// ([`crate::Renderer::write_texture`], issue #222, ADR 0086); 0 = the
    /// target makes none. 256 on the PC, 128 on the Web; 0 on the consoles,
    /// whose textures are converted by the bake, and on the PC's console
    /// profiles.
    pub max_runtime_textures: u16,
    /// Their pixels in all, at 4 bytes each: 16 Mi (64 MB) on the PC, 8 Mi
    /// on the Web.
    pub max_runtime_texels: u32,
    /// Does a draw's [`crate::ModelParams::layers`] blend (Bongo-Kart #82,
    /// [`crate::layers`])? The PC's native profile and the Web: up to three
    /// textures over the base, weighed by a control texture and blended by
    /// height, with relief on the per-pixel tier. `false` on the consoles
    /// and the PC's console profiles, which draw the base alone.
    pub surface_layers: bool,
    /// Do the maps of a [`crate::Surface`] shade a draw (issue #365, ADR
    /// 0121): a normal map, packed occlusion / roughness / metalness, a
    /// height? The PC's native profile and the Web, under the quality
    /// preset's `surface` level. `false` on the consoles and the PC's console
    /// profiles, which load no map and draw the base texture alone (with its
    /// light baked in, `bake_light` in the manifest).
    pub surface_maps: bool,
    /// Does [`crate::Renderer::set_atmosphere`] draw (Bongo-Kart #84, #91,
    /// [`crate::atmosphere`])? The PC's native profile and the Web: a
    /// full-screen pass of height fog lit by the sun, and sun shafts, over
    /// the finished 3D. `false` on the consoles and the PC's console
    /// profiles, whose air is the per-vertex [`crate::render3d::Fog`].
    pub atmosphere: bool,
    /// Does [`crate::Renderer::set_linear_light`] draw (issue #185, ADR
    /// 0067)? The PC's native profile and the Web: sun, ambient, local
    /// lights and the sun's shadow per pixel in linear light
    /// ([`crate::lit`]). `false` elsewhere, which draws
    /// [`crate::Light`] as always.
    pub linear_light: bool,
    /// Does [`crate::Renderer::set_linear_blend`] draw (issue #238, ADR
    /// 0068)? The PC's native profile and the Web, WebGL2 included:
    /// translucent draws, 2D and text mixed in linear light. `false`
    /// elsewhere, where every draw mixes encoded values.
    pub linear_blend: bool,
    /// Local lights [`crate::Renderer::set_light_shadows`] shadows at once
    /// (issue #265, ADR 0084): 2 on the PC's native profile and the Web,
    /// 0 elsewhere, which light through walls as always.
    pub max_shadowed_lights: u8,
    /// Most joints one model's skeleton may have (issue #178, ADR 0055):
    /// 32 on the N64 and the 3DS ([`crate::MAX_JOINTS`], the rigid limb
    /// model), 128 on the PC and the Web ([`crate::MAX_JOINTS_WIDE`]: a
    /// humanoid with fingers is 55 to 65). The bake fails a console's
    /// model past it, naming the model and the per-platform variant key;
    /// strict mode panics on a model past the active profile's.
    pub max_joints: u16,
    /// Do [`crate::Renderer::text_glyphs`] and
    /// [`crate::Renderer::draw_text_fx`] apply (turned, outlined, per-glyph
    /// text)? The PC's native profile and the Web. `false` on the consoles
    /// (and the PC's console profiles): the plain text is drawn, no glyphs
    /// are handed out.
    pub text_effects: bool,
    /// Does [`crate::Renderer::set_scissor`] clip 2D draws? The PC's native
    /// profile and the Web. `false` on the consoles (and the PC's console
    /// profiles), where it is ignored and a UI scroll box shows only whole
    /// rows.
    pub scissor: bool,
    /// Does [`crate::Renderer::draw_triangles_2d`] draw? The PC's native
    /// profile and the Web. `false` on the consoles (and the PC's console
    /// profiles), which draw nothing.
    pub triangles_2d: bool,
    /// Does a draw's matrix place a model as if it had been baked that way,
    /// whatever its scale (issue #222, ADR 0081)? Its normals stay square to
    /// a surface scaled unevenly or sheared, and a mirror (a scale negative on
    /// one axis or on three) shows the same faces. The PC's native profile and
    /// the Web. `false` on the consoles (and the PC's console profiles): a
    /// curved surface scaled unevenly is lit by the matrix itself, and a
    /// mirrored model shows its inside; bake those at their size.
    pub any_scale: bool,
    /// Do [`crate::DrawFlags::BLEND`] and
    /// [`crate::ModelParams::with_order`] decide which draws blend and in
    /// what order (issues #266 and #222, ADR 0082)? The PC's native profile
    /// and the Web. `false` on the consoles (and the PC's console profiles):
    /// a draw blends by its alpha and sorts by its distance.
    pub draw_order: bool,
    /// Do per-draw alpha cutoff ([`crate::Renderer::set_alpha_cutoff`]),
    /// back-faces-only culling ([`crate::Renderer::set_back_faces`]) and
    /// multiply blending ([`crate::Blend::Multiply`]) apply (issue #222,
    /// ADR 0085)? The PC's native profile and the Web. `false` on the
    /// consoles (and the PC's console profiles), which keep the fixed 0.5
    /// cutout, front/both culling and alpha/additive blending.
    pub draw_modes: bool,
    /// Draws given a sway move with the frame's wind (issue #374,
    /// [`crate::wind`], [`crate::Renderer::set_sway`]): PC native and the
    /// Web. Elsewhere plants stand still.
    pub wind_sway: bool,
    /// Most triangles a scene's foliage may bake into its merged patches
    /// (issue #374): the consoles have no instancing. 0: no foliage on this
    /// target; `u32::MAX`: drawn instanced, no bake ceiling.
    pub max_foliage_tris: u32,
    /// Does [`crate::SpriteParams::filter`] choose how a sprite is read
    /// (issue #249)? The PC's native profile and the Web. `false` on the
    /// consoles (and the PC's console profiles, and under the N64 look),
    /// which read every sprite as they always did.
    pub sprite_filter: bool,
    /// Most weights per vertex a skin blends: 2 on the consoles (opt-in
    /// `skinning = "smooth"`, `SKW2`), 4 on the PC and the Web
    /// (`skinning = "smooth4"`, `SKW4`). A model that asks for four bakes
    /// its two strongest for a console.
    pub max_skin_weights: u8,
    /// Can [`crate::Platform::set_cursor`] show, hide or lock the mouse
    /// cursor (issue #221, ADR 0080)? `true` on the PC and the Web; `false`
    /// on the consoles (and the PC's console profiles), where the call is a
    /// documented no-op.
    pub cursor_control: bool,
    /// Do stylized toon light bands and inverted-hull outlines draw
    /// ([`crate::toon`], issue #400, ADR 0115)? `true` on the PC's native
    /// profile and the Web; `false` on the consoles and the PC's console
    /// profiles, where [`crate::Renderer::toon`] returns [`crate::LayersId::NONE`].
    pub toon: bool,
    /// Most spring chains that move on one character
    /// ([`crate::Renderer::pose_springs`], issue #399, ADR 0114); the model's
    /// others stay as posed. 0 on the N64, whose limbs are rigid parts.
    pub max_spring_chains: u8,
}

/// How a texture's texels sit in texture memory: the N64 formats the
/// asset pipeline picks per texture (`trino_asset_pipeline::N64Format`),
/// and RGBA32 for targets with 32-bit textures. The PC's strict mode
/// checks a texture by the format the N64 bake chose for it (GitHub #125:
/// a CI texture has only half of TMEM, a 4-bit one takes half the bytes).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum TexelFormat {
    /// 4-bit palette indices; the 16-color palette sits in TMEM's upper half.
    Ci4,
    /// 8-bit palette indices; the 256-color palette fills TMEM's upper half.
    Ci8,
    /// 4-bit intensity.
    I4,
    /// 8-bit intensity.
    I8,
    /// 16-bit color (the N64's RGBA5551).
    Rgba16,
    /// 32-bit color.
    Rgba32,
}

impl TexelFormat {
    pub const ALL: [TexelFormat; 6] = [
        TexelFormat::Ci4,
        TexelFormat::Ci8,
        TexelFormat::I4,
        TexelFormat::I8,
        TexelFormat::Rgba16,
        TexelFormat::Rgba32,
    ];

    pub const fn bits_per_texel(self) -> u32 {
        match self {
            TexelFormat::Ci4 | TexelFormat::I4 => 4,
            TexelFormat::Ci8 | TexelFormat::I8 => 8,
            TexelFormat::Rgba16 => 16,
            TexelFormat::Rgba32 => 32,
        }
    }

    /// A palette format: its palette takes the upper half of texture
    /// memory, and the texels have the lower half.
    pub const fn paletted(self) -> bool {
        matches!(self, TexelFormat::Ci4 | TexelFormat::Ci8)
    }

    /// The asset pipeline's name (`CI4`, `CI8`, `I4`, `I8`, `RGBA5551` or
    /// `RGBA16`, `RGBA32`).
    pub fn parse(name: &str) -> Option<TexelFormat> {
        Some(match name {
            "CI4" => TexelFormat::Ci4,
            "CI8" => TexelFormat::Ci8,
            "I4" => TexelFormat::I4,
            "I8" => TexelFormat::I8,
            "RGBA5551" | "RGBA16" => TexelFormat::Rgba16,
            "RGBA32" => TexelFormat::Rgba32,
            _ => return None,
        })
    }

    /// The worst case for a target without a known format: 16-bit texels
    /// on a 16-bit target (the N64), else 32-bit.
    pub const fn worst_for(caps: &Caps) -> TexelFormat {
        if caps.color_depth_bits <= 16 {
            TexelFormat::Rgba16
        } else {
            TexelFormat::Rgba32
        }
    }
}

/// Why a piece of content does not fit in a target's [`Caps`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CapsError {
    /// Texture dimensions exceed `max_texture_dim`.
    TextureTooLarge {
        width: u16,
        height: u16,
        max_dim: u16,
    },
    /// Texture byte size exceeds `texture_memory_bytes`.
    TextureExceedsMemory { bytes: u32, budget: u32 },
}

impl Caps {
    /// Nintendo 64: 320x240, 4 KB TMEM, 16-bit framebuffer.
    pub const N64: Caps = Caps {
        screen_width: 320,
        screen_height: 240,
        texture_memory_bytes: 4096,
        max_texture_dim: 256,
        max_sprites_per_frame: 512,
        max_tris_per_frame: 4000,
        max_3d_us_per_frame: 50_000,
        color_depth_bits: 16,
        save_bytes: 2048,
        light_tier: crate::light::LightTier::PerVertex,
        max_local_lights: 2,
        ao_tier: crate::ao::AoTier::Baked,
        water_tier: crate::water::WaterTier::PerVertex,
        max_ripples: crate::water::MAX_RIPPLES as u8,
        ram_bytes: 4 * 1024 * 1024,
        cpu_cores: 1,
        cpu_mhz: 93,
        hw_tier: HwTier::Base,
        crowd_percent: 100,
        particle_percent: 100,
        load_budget_us: 4_000,
        shadow_tier: crate::shadow::ShadowTier::Blob,
        stereo: false,
        anim_ik: false,
        face_tier: crate::anim::face::FaceTier::Cells,
        anim_layers: crate::anim::AnimLayers::AREF,
        post_tier: crate::post::PostTier::Baked,
        max_planar_shadows: 2,
        // The RDP's z: 18 bits, stored compressed (3-bit exponent, 11-bit
        // mantissa).
        depth_bits: 18,
        depth_mantissa: 11,
        family: Family::N64,
        safe_area: (16, 12),
        // 128 (issue #95): a 41-row menu list lays out in ~TBD ms and draws
        // in ~TBD ms on the console (`TRINO_UI_COST`, the ares self-test).
        max_ui_nodes: 128,
        max_ui_draws: 384,
        max_collision_tris: 4096,
        capsule_bodies: false,
        max_dynamic_vertices: 0,
        mipmaps: false,
        max_target_texels: 0,
        max_targets: 0,
        max_runtime_textures: 0,
        max_runtime_texels: 0,
        surface_layers: false,
        surface_maps: false,
        atmosphere: false,
        linear_light: false,
        linear_blend: false,
        max_shadowed_lights: 0,
        max_joints: 32,
        max_skin_weights: 2,
        text_effects: false,
        scissor: false,
        triangles_2d: false,
        any_scale: false,
        draw_order: false,
        draw_modes: false,
        wind_sway: false,
        max_foliage_tris: 0,
        sprite_filter: false,
        cursor_control: false,
        toon: false,
        max_spring_chains: 0,
    };

    /// An N64 with the Expansion Pak: [`Caps::N64`] with 8 MiB of RDRAM.
    /// The CPU, the RSP, the RDP and TMEM are the same, so every frame
    /// budget and the scaling knobs are too; what grows is what fits in
    /// memory (more resident models, textures, sounds, bigger levels).
    /// libdragon's heap takes the extra 4 MiB by itself.
    pub const N64_EXPANDED: Caps = Caps {
        ram_bytes: 8 * 1024 * 1024,
        hw_tier: HwTier::Expanded,
        anim_layers: crate::anim::AnimLayers {
            layers: 2,
            clips: 6,
        },
        max_foliage_tris: 1_000,
        ..Caps::N64
    };

    /// Nintendo 3DS (top screen): 400x240, 24-bit.
    pub const N3DS: Caps = Caps {
        screen_width: 400,
        screen_height: 240,
        texture_memory_bytes: 6 * 1024 * 1024,
        max_texture_dim: 1024,
        max_sprites_per_frame: 4096,
        max_tris_per_frame: 60_000,
        max_3d_us_per_frame: u32::MAX,
        color_depth_bits: 24,
        save_bytes: 64 * 1024,
        light_tier: crate::light::LightTier::PerVertex,
        max_local_lights: 4,
        ao_tier: crate::ao::AoTier::Baked,
        water_tier: crate::water::WaterTier::VertexProgram,
        max_ripples: crate::water::MAX_RIPPLES as u8,
        ram_bytes: 64 * 1024 * 1024,
        cpu_cores: 1,
        cpu_mhz: 268,
        hw_tier: HwTier::Base,
        crowd_percent: 100,
        particle_percent: 100,
        load_budget_us: 6_000,
        shadow_tier: crate::shadow::ShadowTier::Planar,
        stereo: true,
        anim_ik: true,
        face_tier: crate::anim::face::FaceTier::Cells,
        anim_layers: crate::anim::AnimLayers {
            layers: 2,
            clips: 6,
        },
        post_tier: crate::post::PostTier::Baked,
        max_planar_shadows: 255,
        // DEPTH24_STENCIL8, the 3D in its band (35%) of citro2d's range.
        depth_bits: 22,
        depth_mantissa: 0,
        family: Family::N3ds,
        safe_area: (0, 0),
        max_ui_nodes: 128,
        max_ui_draws: 2048,
        max_collision_tris: 16_384,
        capsule_bodies: false,
        max_dynamic_vertices: 0,
        mipmaps: false,
        max_target_texels: 0,
        max_targets: 0,
        max_runtime_textures: 0,
        max_runtime_texels: 0,
        surface_layers: false,
        surface_maps: false,
        atmosphere: false,
        linear_light: false,
        linear_blend: false,
        max_shadowed_lights: 0,
        max_joints: 32,
        max_skin_weights: 2,
        text_effects: false,
        scissor: false,
        triangles_2d: false,
        any_scale: false,
        draw_order: false,
        draw_modes: false,
        wind_sway: false,
        max_foliage_tris: 3_000,
        sprite_filter: false,
        cursor_control: false,
        toon: false,
        max_spring_chains: 2,
    };

    /// A New Nintendo 3DS (or New 2DS XL) with the speedup on: 804 MHz, the
    /// 2 MB L2 cache, a second application core. The GPU and the screens
    /// are the 3DS's. The CPU-bound 3D path (draws off `gpu_check`) and the
    /// game's own update run up to 3x faster, hence twice the crowds and
    /// particles. The memory budget stays the `.3dsx`'s 64 MiB.
    pub const N3DS_NEW: Caps = Caps {
        cpu_cores: 2,
        cpu_mhz: 804,
        hw_tier: HwTier::Expanded,
        crowd_percent: 200,
        particle_percent: 200,
        anim_layers: crate::anim::AnimLayers::MAX,
        max_spring_chains: 4,
        max_foliage_tris: 6_000,
        ..Caps::N3DS
    };

    /// PC: generous defaults; the internal resolution follows the active
    /// console-simulation profile, not this table.
    pub const PC: Caps = Caps {
        screen_width: 1920,
        screen_height: 1080,
        texture_memory_bytes: u32::MAX,
        max_texture_dim: 4096,
        max_sprites_per_frame: u32::MAX,
        max_tris_per_frame: u32::MAX,
        max_3d_us_per_frame: u32::MAX,
        color_depth_bits: 32,
        save_bytes: 1024 * 1024,
        light_tier: crate::light::LightTier::PerPixel,
        max_local_lights: 8,
        ao_tier: crate::ao::AoTier::ScreenSpace,
        water_tier: crate::water::WaterTier::PerPixel,
        max_ripples: crate::water::MAX_RIPPLES as u8,
        ram_bytes: u32::MAX,
        cpu_cores: 0,
        cpu_mhz: 0,
        hw_tier: HwTier::Base,
        crowd_percent: 100,
        particle_percent: 100,
        load_budget_us: 8_000,
        shadow_tier: crate::shadow::ShadowTier::Map,
        stereo: false,
        anim_ik: true,
        face_tier: crate::anim::face::FaceTier::Joints,
        anim_layers: crate::anim::AnimLayers::MAX,
        post_tier: crate::post::PostTier::Full,
        max_planar_shadows: 255,
        // Depth32Float: z near 1 keeps 24 bits; two for the rasterizer's
        // interpolation.
        depth_bits: 22,
        depth_mantissa: 0,
        family: Family::Pc,
        safe_area: (0, 0),
        max_ui_nodes: 512,
        max_ui_draws: 16_384,
        max_collision_tris: 1_000_000,
        capsule_bodies: false,
        max_dynamic_vertices: 65_536,
        mipmaps: true,
        max_target_texels: 1 << 20,
        max_targets: 4,
        max_runtime_textures: 256,
        max_runtime_texels: 16 << 20,
        surface_layers: true,
        surface_maps: true,
        atmosphere: true,
        linear_light: true,
        linear_blend: true,
        max_shadowed_lights: crate::lamp_shadow::MAX_SHADOWED_LIGHTS as u8,
        max_joints: 128,
        max_skin_weights: 4,
        text_effects: true,
        scissor: true,
        triangles_2d: true,
        any_scale: true,
        draw_order: true,
        draw_modes: true,
        wind_sway: true,
        max_foliage_tris: u32::MAX,
        sprite_filter: true,
        cursor_control: true,
        toon: true,
        max_spring_chains: 16,
    };

    /// A web browser (WebGPU, or WebGL2 where there is none; issue #47):
    /// the PC's tiers with a budget a phone's browser holds. 4096 is the
    /// texture size every WebGL2 device samples (the spec's floor is 2048,
    /// no shipping browser stops there), 1 GiB the texture memory of a
    /// mid-range phone's tab, 1 MiB of save the `localStorage` quota keeps
    /// with room (it stores base64). The triangle cap is strict mode's
    /// fillrate warning for mobile GPUs, not a desktop limit.
    pub const WEB: Caps = Caps {
        screen_width: 1920,
        screen_height: 1080,
        texture_memory_bytes: 1 << 30,
        max_texture_dim: 4096,
        max_sprites_per_frame: u32::MAX,
        max_tris_per_frame: 1_000_000,
        max_3d_us_per_frame: u32::MAX,
        color_depth_bits: 32,
        save_bytes: 1024 * 1024,
        light_tier: crate::light::LightTier::PerPixel,
        max_local_lights: 8,
        ao_tier: crate::ao::AoTier::ScreenSpace,
        water_tier: crate::water::WaterTier::PerPixel,
        max_ripples: crate::water::MAX_RIPPLES as u8,
        ram_bytes: u32::MAX,
        cpu_cores: 0,
        cpu_mhz: 0,
        hw_tier: HwTier::Base,
        crowd_percent: 100,
        particle_percent: 100,
        load_budget_us: 8_000,
        shadow_tier: crate::shadow::ShadowTier::Map,
        stereo: false,
        anim_ik: true,
        face_tier: crate::anim::face::FaceTier::Joints,
        anim_layers: crate::anim::AnimLayers::MAX,
        post_tier: crate::post::PostTier::Full,
        max_planar_shadows: 255,
        // Depth32Float: z near 1 keeps 24 bits; two for the rasterizer's
        // interpolation.
        depth_bits: 22,
        depth_mantissa: 0,
        family: Family::Web,
        safe_area: (0, 0),
        max_ui_nodes: 512,
        max_ui_draws: 16_384,
        max_collision_tris: 1_000_000,
        capsule_bodies: false,
        max_dynamic_vertices: 65_536,
        mipmaps: true,
        max_target_texels: 1 << 20,
        max_targets: 4,
        max_runtime_textures: 128,
        max_runtime_texels: 8 << 20,
        surface_layers: true,
        surface_maps: true,
        atmosphere: true,
        linear_light: true,
        linear_blend: true,
        max_shadowed_lights: crate::lamp_shadow::MAX_SHADOWED_LIGHTS as u8,
        max_joints: 128,
        max_skin_weights: 4,
        text_effects: true,
        scissor: true,
        triangles_2d: true,
        any_scale: true,
        draw_order: true,
        draw_modes: true,
        wind_sway: true,
        max_foliage_tris: u32::MAX,
        sprite_filter: true,
        cursor_control: true,
        toon: true,
        max_spring_chains: 16,
    };

    /// The same console's table for `tier`: [`Caps::N64`] ↔
    /// [`Caps::N64_EXPANDED`], [`Caps::N3DS`] ↔ [`Caps::N3DS_NEW`]. Targets
    /// with one tier (PC, Web) return themselves. Fields a host overrode
    /// (the PC's internal resolution) are kept.
    pub const fn with_tier(self, tier: HwTier) -> Caps {
        // The consoles are told apart by their CPU clock (93 MHz; 268 or
        // 804 MHz); the PC and the Web leave it 0.
        let (base, expanded) = match self.cpu_mhz {
            93 => (Caps::N64, Caps::N64_EXPANDED),
            268 | 804 => (Caps::N3DS, Caps::N3DS_NEW),
            _ => return self,
        };
        let table = match tier {
            HwTier::Base => base,
            HwTier::Expanded => expanded,
        };
        Caps {
            ram_bytes: table.ram_bytes,
            cpu_cores: table.cpu_cores,
            cpu_mhz: table.cpu_mhz,
            hw_tier: table.hw_tier,
            crowd_percent: table.crowd_percent,
            particle_percent: table.particle_percent,
            anim_layers: table.anim_layers,
            max_spring_chains: table.max_spring_chains,
            max_foliage_tris: table.max_foliage_tris,
            ..self
        }
    }

    /// One step of the depth buffer at the engine's `z` (`1 - NEAR/z`,
    /// 0..1): `2^-depth_bits`, or for a compressed format the coarser of
    /// that and the mantissa's step (the RDP's: `(1 - z) / 2^11`, an upper
    /// bound within each exponent). What a blob or planar shadow is moved
    /// toward the camera by, a few times ([`crate::shadow::shadow_z`]).
    pub fn depth_step(&self, z: f32) -> f32 {
        let fixed = 1.0 / (1u32 << self.depth_bits) as f32;
        if self.depth_mantissa == 0 {
            return fixed;
        }
        let mantissa = (1.0 - z) / (1u32 << self.depth_mantissa) as f32;
        fixed.max(mantissa)
    }

    /// The smallest difference in view depth this target's depth buffer
    /// still tells apart at view depth `w`, under a camera whose near plane
    /// is `near` (the engine's z is `1 - near / w`, so one step of
    /// [`depth_step`](Self::depth_step) in z is `step * w² / near` in
    /// depth). A farther near plane resolves finer: on the N64 beyond a few
    /// meters (the 18-bit z's fixed steps) 0.3 resolves six times finer
    /// than 0.05; close up the compressed format's step is a fixed fraction
    /// of the depth and the near plane does not matter.
    pub fn depth_resolution(&self, near: f32, w: f32) -> f32 {
        self.depth_step(1.0 - near / w) * w * w / near
    }

    /// The base tier's table of the same console ([`with_tier`](Self::with_tier)).
    pub const fn base(self) -> Caps {
        self.with_tier(HwTier::Base)
    }

    /// How many more characters this tier affords than the base one (1.0
    /// on every base tier and on the Expansion Pak, 2.0 on the New 3DS).
    /// Advisory: multiply a crowd authored for the base console.
    pub fn crowd_scale(&self) -> f32 {
        self.crowd_percent as f32 / 100.0
    }

    /// How many more particles this tier affords (see
    /// [`crowd_scale`](Self::crowd_scale)). Particle effects can also name
    /// a cap per tier in their file (`n64_expanded`, `n3ds_new`).
    pub fn particle_scale(&self) -> f32 {
        self.particle_percent as f32 / 100.0
    }

    /// `n` characters authored for the base tier, scaled for this one, in
    /// integers (`n × crowd_percent / 100`, rounded down).
    pub const fn crowd(&self, n: u32) -> u32 {
        n * self.crowd_percent as u32 / 100
    }

    /// `n` particles authored for the base tier, scaled for this one.
    pub const fn particles(&self, n: u32) -> u32 {
        n * self.particle_percent as u32 / 100
    }

    /// Validate a texture of `width`x`height` at `bytes_per_pixel` against
    /// this budget.
    pub fn validate_texture(
        &self,
        width: u16,
        height: u16,
        bytes_per_pixel: u32,
    ) -> Result<(), CapsError> {
        if width > self.max_texture_dim || height > self.max_texture_dim {
            return Err(CapsError::TextureTooLarge {
                width,
                height,
                max_dim: self.max_texture_dim,
            });
        }
        let bytes = width as u32 * height as u32 * bytes_per_pixel;
        if bytes > self.texture_memory_bytes {
            return Err(CapsError::TextureExceedsMemory {
                bytes,
                budget: self.texture_memory_bytes,
            });
        }
        Ok(())
    }

    /// Texture-memory bytes the texels of a `width`x`height` texture in
    /// `format` take when loaded whole, and the room they have: rows are
    /// padded to 8 bytes (the RDP's TMEM lines), and a palette format's
    /// texels get the lower half of texture memory (its palette is loaded
    /// into the upper half). On the N64 that is the room the shim's
    /// resident text atlas and a 3D draw hold a texture to.
    pub const fn texture_texels(&self, format: TexelFormat, width: u32, height: u32) -> (u64, u64) {
        let row = (width as u64 * format.bits_per_texel() as u64).div_ceil(8);
        let used = row.next_multiple_of(8) * height as u64;
        let room = if format.paletted() {
            self.texture_memory_bytes as u64 / 2
        } else {
            self.texture_memory_bytes as u64
        };
        (used, room)
    }

    /// [`validate_texture`](Self::validate_texture) by the texture's format
    /// ([`texture_texels`](Self::texture_texels)) instead of a byte count
    /// per pixel.
    pub fn validate_texture_as(
        &self,
        width: u16,
        height: u16,
        format: TexelFormat,
    ) -> Result<(), CapsError> {
        if width > self.max_texture_dim || height > self.max_texture_dim {
            return Err(CapsError::TextureTooLarge {
                width,
                height,
                max_dim: self.max_texture_dim,
            });
        }
        let (used, room) = self.texture_texels(format, width as u32, height as u32);
        if used > room {
            return Err(CapsError::TextureExceedsMemory {
                bytes: used.min(u32::MAX as u64) as u32,
                budget: room as u32,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn n64_rejects_texture_over_tmem() {
        // 64x64 @ 2 bytes/pixel = 8192 bytes > 4096 TMEM.
        let err = Caps::N64.validate_texture(64, 64, 2).unwrap_err();
        assert_eq!(
            err,
            CapsError::TextureExceedsMemory {
                bytes: 8192,
                budget: 4096
            }
        );
    }

    #[test]
    fn n64_accepts_texture_within_tmem() {
        // 32x32 @ 2 bytes/pixel = 2048 bytes.
        assert!(Caps::N64.validate_texture(32, 32, 2).is_ok());
        // 64x64 @ 0.5 byte/pixel (CI4) would be 2048 bytes, but the API takes
        // whole bytes; CI4 is validated by the asset pipeline in Fase 2.
    }

    /// GitHub #125: the room depends on the format, not a byte count per
    /// pixel — CI textures have 2 KB, 4-bit ones take half the bytes.
    #[test]
    fn n64_texture_room_follows_the_format() {
        let n64 = Caps::N64;
        // trino5x7 before #99 (CI4, 72x40 texels): 5760 bytes counted as
        // 16-bit; 1600 of texels (36-byte rows padded to 40) against CI's
        // 2 KB.
        assert_eq!(n64.texture_texels(TexelFormat::Ci4, 72, 40), (1600, 2048));
        assert!(n64.validate_texture_as(72, 40, TexelFormat::Ci4).is_ok());
        // 64x64 CI4 = 2048 bytes: exactly the room beside the palette.
        assert!(n64.validate_texture_as(64, 64, TexelFormat::Ci4).is_ok());
        // 48x48 CI8 = 2304 bytes: under 4 KB, over the CI room.
        assert_eq!(
            n64.validate_texture_as(48, 48, TexelFormat::Ci8),
            Err(CapsError::TextureExceedsMemory {
                bytes: 2304,
                budget: 2048
            })
        );
        // 64x64 I4 = 2048 bytes: fits, where 16-bit texels would not.
        assert!(n64.validate_texture_as(64, 64, TexelFormat::I4).is_ok());
        assert!(n64.validate_texture(64, 64, 2).is_err());
        // 64x32 I8 and 32x32 RGBA16 fill or half-fill 4 KB.
        assert!(n64.validate_texture_as(64, 64, TexelFormat::I8).is_ok());
        assert!(n64.validate_texture_as(64, 65, TexelFormat::I8).is_err());
        assert!(n64.validate_texture_as(32, 64, TexelFormat::Rgba16).is_ok());
        // Rows pad to 8 bytes: 3 texels of RGBA16 take a whole line.
        assert_eq!(n64.texture_texels(TexelFormat::Rgba16, 3, 10), (80, 4096));
        assert_eq!(n64.texture_texels(TexelFormat::I4, 1, 4), (32, 4096));
    }

    #[test]
    fn texel_formats_parse_the_pipeline_names() {
        for (name, f) in [
            ("CI4", TexelFormat::Ci4),
            ("CI8", TexelFormat::Ci8),
            ("I4", TexelFormat::I4),
            ("I8", TexelFormat::I8),
            ("RGBA5551", TexelFormat::Rgba16),
            ("RGBA16", TexelFormat::Rgba16),
            ("RGBA32", TexelFormat::Rgba32),
        ] {
            assert_eq!(TexelFormat::parse(name), Some(f));
        }
        assert_eq!(TexelFormat::parse("ETC1"), None);
        assert_eq!(TexelFormat::worst_for(&Caps::N64), TexelFormat::Rgba16);
        assert_eq!(TexelFormat::worst_for(&Caps::PC), TexelFormat::Rgba32);
    }

    #[test]
    fn n64_rejects_oversized_dimension() {
        let err = Caps::N64.validate_texture(512, 16, 2).unwrap_err();
        assert!(matches!(
            err,
            CapsError::TextureTooLarge { max_dim: 256, .. }
        ));
    }

    #[test]
    fn pc_accepts_large_textures() {
        assert!(Caps::PC.validate_texture(4096, 4096, 4).is_ok());
    }

    #[test]
    fn web_has_the_pc_tiers_and_a_browser_budget() {
        let web = Caps::WEB;
        assert_eq!(web.light_tier, Caps::PC.light_tier);
        assert_eq!(web.ao_tier, Caps::PC.ao_tier);
        assert_eq!(web.water_tier, Caps::PC.water_tier);
        assert_eq!(web.shadow_tier, Caps::PC.shadow_tier);
        assert!(web.validate_texture(4096, 4096, 4).is_ok());
        assert!(matches!(
            web.validate_texture(8192, 16, 4),
            Err(CapsError::TextureTooLarge { max_dim: 4096, .. })
        ));
        assert!(web.save_bytes >= Caps::N3DS.save_bytes);
    }

    #[test]
    fn post_tiers_follow_the_hardware() {
        use crate::post::PostTier;
        assert_eq!(Caps::N64.post_tier, PostTier::Baked);
        assert_eq!(Caps::N64_EXPANDED.post_tier, PostTier::Baked);
        assert_eq!(Caps::N3DS.post_tier, PostTier::Baked);
        assert_eq!(Caps::N3DS_NEW.post_tier, PostTier::Baked);
        assert_eq!(Caps::PC.post_tier, PostTier::Full);
        assert_eq!(Caps::WEB.post_tier, PostTier::Full);
    }

    #[test]
    fn shadow_tiers_follow_the_hardware() {
        use crate::shadow::ShadowTier;
        assert_eq!(Caps::N64.shadow_tier, ShadowTier::Blob);
        assert_eq!(Caps::N64_EXPANDED.shadow_tier, ShadowTier::Blob);
        assert_eq!(Caps::N3DS.shadow_tier, ShadowTier::Planar);
        assert_eq!(Caps::N3DS_NEW.shadow_tier, ShadowTier::Planar);
        assert_eq!(Caps::PC.shadow_tier, ShadowTier::Map);
        assert_eq!(Caps::WEB.shadow_tier, ShadowTier::Map);
        // The N64 projects a couple of hero casters; the rest are blobs.
        assert_eq!(Caps::N64.max_planar_shadows, 2);
        assert_eq!((Caps::N64.depth_bits, Caps::N64.depth_mantissa), (18, 11));
    }

    #[test]
    fn expanded_tiers_only_change_what_their_hardware_adds() {
        // The Expansion Pak: memory, and what it holds (a second animation
        // layer's pose table, issue #112; plants, issue #374).
        let x = Caps::N64_EXPANDED;
        assert_eq!(x.ram_bytes, 2 * Caps::N64.ram_bytes);
        assert_eq!(x.hw_tier, HwTier::Expanded);
        assert_eq!((x.anim_layers.layers, x.anim_layers.clips), (2, 6));
        assert_eq!(
            Caps {
                ram_bytes: Caps::N64.ram_bytes,
                hw_tier: HwTier::Base,
                anim_layers: crate::anim::AnimLayers::AREF,
                max_foliage_tris: Caps::N64.max_foliage_tris,
                ..x
            },
            Caps::N64
        );
        assert_eq!((x.crowd_scale(), x.particle_scale()), (1.0, 1.0));
        // The New 3DS: CPU (clock, a core), so the scaling knobs.
        let n = Caps::N3DS_NEW;
        assert_eq!((n.cpu_mhz, n.cpu_cores), (804, 2));
        assert_eq!((n.crowd_scale(), n.particle_scale()), (2.0, 2.0));
        assert_eq!((n.crowd(10), n.particles(8)), (20, 16));
        assert_eq!(n.ram_bytes, Caps::N3DS.ram_bytes);
        assert_eq!(
            Caps {
                cpu_cores: 1,
                cpu_mhz: 268,
                hw_tier: HwTier::Base,
                crowd_percent: 100,
                particle_percent: 100,
                anim_layers: Caps::N3DS.anim_layers,
                max_spring_chains: Caps::N3DS.max_spring_chains,
                max_foliage_tris: Caps::N3DS.max_foliage_tris,
                ..n
            },
            Caps::N3DS
        );
        // Base tiers scale by 1.
        for c in [Caps::N64, Caps::N3DS, Caps::PC, Caps::WEB] {
            assert_eq!(c.hw_tier, HwTier::Base);
            assert_eq!((c.crowd(7), c.particles(7)), (7, 7));
        }
    }

    #[test]
    fn with_tier_maps_each_console_to_its_other_table() {
        assert_eq!(Caps::N64.with_tier(HwTier::Expanded), Caps::N64_EXPANDED);
        assert_eq!(Caps::N64_EXPANDED.with_tier(HwTier::Base), Caps::N64);
        assert_eq!(Caps::N3DS.with_tier(HwTier::Expanded), Caps::N3DS_NEW);
        assert_eq!(Caps::N3DS_NEW.base(), Caps::N3DS);
        for c in [Caps::N64, Caps::N3DS, Caps::N64_EXPANDED, Caps::N3DS_NEW] {
            assert_eq!(c.with_tier(c.hw_tier), c);
        }
        // One tier on the PC and the Web.
        assert_eq!(Caps::PC.with_tier(HwTier::Expanded), Caps::PC);
        assert_eq!(Caps::WEB.with_tier(HwTier::Expanded), Caps::WEB);
        // A host's own resolution survives (the PC's N64 profile).
        let sim = Caps {
            screen_width: 640,
            ..Caps::N64
        };
        let x = sim.with_tier(HwTier::Expanded);
        assert_eq!(
            (x.screen_width, x.ram_bytes),
            (640, Caps::N64_EXPANDED.ram_bytes)
        );
        assert_eq!(HwTier::ALL.map(HwTier::key), ["base", "expanded"]);
    }
}
