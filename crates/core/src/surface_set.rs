//! Surfaces with maps (issue #365, ADR 0121): a normal map, a packed
//! occlusion / roughness / metalness map and a height over a draw's texture,
//! together with its layers ([`crate::layers`]).
//!
//! A flat picture of bricks is as flat as the wall under it: the light never
//! finds the mortar. A [`Surface`] gives every pixel its own direction
//! ([`SurfaceMaps::normal`]), how rough and how metallic it is and how much
//! of the sky it sees ([`SurfaceMaps::orm`]), and the light the engine
//! already has does the rest.
//!
//! - **The base color** is the draw's own texture, as always, with no light
//!   painted in it.
//! - **The normal map** is glTF's: red to the right, green **up** the
//!   picture. It needs no tangents in the mesh: the shader finds the
//!   picture's directions on the surface by itself, mirrored and turned UVs
//!   included.
//! - **Occlusion, roughness, metalness** share one texture (red, green,
//!   blue, glTF's order). Roughness replaces the draw's
//!   [`gloss`](crate::ModelParams::gloss) and metalness its
//!   [`metal`](crate::ModelParams::metal); occlusion darkens the light
//!   from all around (the ambient, and the surroundings a surface mirrors),
//!   never the sun nor a lamp.
//! - **The height** tilts the normal where there is no normal map
//!   ([`SurfaceMaps::relief_mm`]).
//!
//! **Tiers** ([`crate::Caps::surface_maps`]): the PC's native profile and the
//! Web draw them, on both T&L paths and both lighting tiers. The N64, the
//! 3DS and the PC's console profiles draw the base texture with the draw's
//! own gloss and metal, and load no map: what the light does there is baked
//! into the color (`bake_light` in the manifest). The quality preset's
//! [`surface`](crate::QualitySettings::surface) level `Off` does the same on
//! a slow machine.
//!
//! **A draw names its surface by a [`LayersId`]** the renderer hands out
//! ([`crate::Renderer::surface`], interned by value), in
//! [`crate::ModelParams::layers`]; [`Surface::over`] does it:
//!
//! ```
//! use trino_core::{ModelParams, Renderer, SpriteId, Surface, SurfaceMaps};
//! static WALL: Surface = Surface::of(SurfaceMaps::new(
//!     SpriteId::from_path("sprites/wall_n"),
//!     SpriteId::from_path("sprites/wall_orm"),
//! ));
//! fn wall(r: &mut dyn Renderer) -> ModelParams {
//!     WALL.over(r, &ModelParams { gloss: 60, ..ModelParams::DEFAULT })
//! }
//! # let _ = wall;
//! ```
//!
//! From [`Frame`] on, this is the CPU reference of the shader
//! (`render-wgpu`'s `surface.wgsl`): the renderer's tests hold the GPU to it.

use crate::SpriteId;
use crate::layers::{LayerBlend, MAX_SLOTS, Projection, SurfaceLayer, SurfaceLayers};
use crate::math::Color;
use crate::math3d::sqrt;
use crate::render::{DetailTexture, ModelParams, Renderer};

/// No map in a slot of [`SurfaceMaps`].
pub const NO_MAP: SpriteId = SpriteId(0);

/// The pictures that shade a surface. Every field is an integer, so a set is
/// its own key.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct SurfaceMaps {
    /// Directions: red to the right, green up the picture ([`NO_MAP`] =
    /// none). `kind = "normal"` in the manifest.
    pub normal: SpriteId,
    /// Occlusion, roughness, metalness in red, green and blue.
    /// `kind = "orm"`.
    pub orm: SpriteId,
    /// The height, 0 (deepest) to 1. `kind = "height"`.
    pub height: SpriteId,
    /// How strong the normal map is, in 1/64 (64 = as painted, 0 = flat).
    pub normal_scale_64: u8,
    /// What the map's shine (1 - roughness) is multiplied by, of 255.
    pub gloss: u8,
    /// What the map's metalness is multiplied by, of 255.
    pub metal: u8,
    /// How high white stands over black in [`height`](Self::height), in
    /// millimetres, for the light alone: it tilts the normal as the layers'
    /// relief does. Ignored with a normal map, which holds that slope
    /// already. 0 = flat.
    pub relief_mm: u8,
}

impl SurfaceMaps {
    /// No map at all.
    pub const NONE: SurfaceMaps = SurfaceMaps {
        normal: NO_MAP,
        orm: NO_MAP,
        height: NO_MAP,
        normal_scale_64: 64,
        gloss: 255,
        metal: 255,
        relief_mm: 0,
    };

    /// A normal map and a packed occlusion / roughness / metalness map,
    /// either of them [`NO_MAP`].
    pub const fn new(normal: SpriteId, orm: SpriteId) -> SurfaceMaps {
        SurfaceMaps {
            normal,
            orm,
            ..SurfaceMaps::NONE
        }
    }

    /// With a height map whose white stands `relief_mm` over its black.
    pub const fn with_height(self, height: SpriteId, relief_mm: u8) -> SurfaceMaps {
        SurfaceMaps {
            height,
            relief_mm,
            ..self
        }
    }

    /// With the normal map's strength multiplied by `scale` (0..=3.98).
    pub const fn scaled(self, scale: f32) -> SurfaceMaps {
        let s = if scale > 0.0 { scale * 64.0 + 0.5 } else { 0.0 };
        SurfaceMaps {
            // Saturates at 255 (and a NaN is 0).
            normal_scale_64: s as u8,
            ..self
        }
    }

    /// There is no map here.
    pub const fn is_none(&self) -> bool {
        self.normal.0 == 0 && self.orm.0 == 0 && self.height.0 == 0
    }

    /// The normal map's strength (1 = as painted).
    pub fn normal_scale(&self) -> f32 {
        self.normal_scale_64 as f32 / 64.0
    }

    /// The height's span in world units (metres).
    pub fn relief(&self) -> f32 {
        self.relief_mm as f32 / 1000.0
    }
}

/// How far under the face a height lies, in the units of its `span` (white
/// over black): 1 is on the polygon, 0.5 half the span below it. The relief
/// edges (ADR 0124) move a mesh by this, so that it meets the surface's own
/// depth.
pub fn below_face(height: f32, span: f32) -> f32 {
    (1.0 - height) * span
}

impl Default for SurfaceMaps {
    fn default() -> Self {
        SurfaceMaps::NONE
    }
}

/// Parallax by the height (issue #366, ADR 0122): the texture is read where
/// the view ray meets the surface the height describes, so a stone hides the
/// joint behind it. PC and Web, by the quality preset's
/// [`surface`](crate::QualitySettings::surface) level: `Low` shifts once,
/// `Medium` marches the ray, `High` marches it and lets the relief shade
/// itself from the sun.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Parallax {
    /// How far black lies under white, in millimetres of the real surface
    /// (one world unit is a metre): the same whatever the tiling.
    pub depth_mm: u16,
    /// The most samples of the march, [`MIN_STEPS`](Self::MIN_STEPS) to
    /// [`MAX_STEPS`](Self::MAX_STEPS): all of them at a grazing angle, a
    /// quarter facing the surface, fewer as it fades.
    pub steps: u8,
    /// Where it starts to fade and where it is gone, in decimetres from the
    /// eye.
    pub fade_dm: [u16; 2],
    /// [`SHADOW`](Self::SHADOW) and [`WRITE_DEPTH`](Self::WRITE_DEPTH).
    pub flags: u8,
}

impl Parallax {
    /// The height shades itself from the sun.
    pub const SHADOW: u8 = 1;
    /// The draw writes the depth of what it shows, not of its flat face.
    pub const WRITE_DEPTH: u8 = 2;
    /// The height marched is not this surface's own: a projected decal's,
    /// over the surface it was cut from (ADR 0129). The mesh carries that
    /// surface's coordinates in `UV2 `.
    pub const UNDER: u8 = 4;
    /// The fewest and the most samples a march takes.
    pub const MIN_STEPS: u8 = 4;
    pub const MAX_STEPS: u8 = 64;
    /// The samples of the march toward the sun.
    pub const SHADOW_STEPS: u32 = 8;
    /// How much of the sun a height this far over its ray takes away, per
    /// unit of the whole depth.
    pub const SHADOW_SHARPNESS: f32 = 6.0;
    /// The silhouette's clip: how flat the view (and the sun) may lie on the
    /// surface for the shift. The read point is never further than 10 depths
    /// along the surface.
    pub const MIN_VIEW_Z: f32 = 0.1;

    /// How far black lies under white, in world units.
    pub fn depth(&self) -> f32 {
        f32::from(self.depth_mm) / 1000.0
    }

    /// Where it starts to fade and where it is gone, from the eye, in world
    /// units.
    pub fn fade(&self) -> (f32, f32) {
        let [a, b] = self.fade_dm.map(|v| f32::from(v) / 10.0);
        (a, b)
    }

    pub const fn casts_shadow(&self) -> bool {
        self.flags & Self::SHADOW != 0
    }

    pub const fn is_under(&self) -> bool {
        self.flags & Self::UNDER != 0
    }

    pub const fn writes_depth(&self) -> bool {
        self.flags & Self::WRITE_DEPTH != 0
    }
}

/// Which palette of materials a draw uses (issue #367, ADR 0123):
/// `fnv1a("surfaces/<name>")`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PaletteId(pub u32);

/// A palette and the colors of its tint groups. Carried and stored with the
/// set; nothing draws it yet.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct PaletteRef {
    pub id: PaletteId,
    pub tints: [Color; 4],
}

/// Everything that shades a draw's pixels past its texture, interned as one
/// ([`crate::Renderer::surface`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Surface {
    pub maps: SurfaceMaps,
    pub layers: Option<SurfaceLayers>,
    pub parallax: Option<Parallax>,
    pub palette: Option<PaletteRef>,
    /// The draw's detail layer ([`ModelParams::detail`]), which a baked
    /// scene keeps here ([`over`](Self::over) hands it to the draw). No part
    /// of what the renderer interns.
    pub detail: Option<DetailTexture>,
}

/// Bytes of [`Surface::pack`].
pub const SURFACE_SET_BYTES: usize = 104;

/// Where a packed set's layers start, and its slots after them.
const LAYERS_AT: usize = 52;
const SLOTS_AT: usize = LAYERS_AT + 8;
const SLOT_BYTES: usize = 10;

/// Flags of a packed set (byte 0).
const HAS_LAYERS: u8 = 1;
const HAS_PARALLAX: u8 = 2;
const HAS_PALETTE: u8 = 4;
const HAS_DETAIL: u8 = 8;

impl Surface {
    /// No map, no layers: the draw as it is.
    pub const NONE: Surface = Surface {
        maps: SurfaceMaps::NONE,
        layers: None,
        parallax: None,
        palette: None,
        detail: None,
    };

    /// A surface of these maps alone.
    pub const fn of(maps: SurfaceMaps) -> Surface {
        Surface {
            maps,
            ..Surface::NONE
        }
    }

    /// With these layers over the base.
    pub const fn with_layers(self, layers: SurfaceLayers) -> Surface {
        Surface {
            layers: Some(layers),
            ..self
        }
    }

    /// A v23 reader would not draw this set as written
    /// ([`TSCN_PALETTE_VERSION`](crate::scene::TSCN_PALETTE_VERSION)).
    pub const fn needs_palette_version(&self) -> bool {
        let extended = match &self.layers {
            Some(l) => l.is_extended(),
            None => false,
        };
        self.palette.is_some() || extended
    }

    /// The height's span in world units: the parallax's depth where it
    /// marches, else the layers' relief where they have one, else the maps'
    /// (as the shader reads it).
    pub fn height_span(&self) -> f32 {
        if let Some(p) = &self.parallax {
            return f32::from(p.depth_mm) / 1000.0;
        }
        match &self.layers {
            Some(l) if l.relief_mm > 0 => f32::from(l.relief_mm) / 1000.0,
            _ => self.maps.relief(),
        }
    }

    /// Layers at most: what [`crate::Renderer::surface_layers`] draws already.
    pub const fn is_plain(&self) -> bool {
        let extended = match &self.layers {
            Some(l) => l.is_extended(),
            None => false,
        };
        self.maps.is_none() && self.parallax.is_none() && self.palette.is_none() && !extended
    }

    /// Nothing at all.
    pub const fn is_none(&self) -> bool {
        self.is_plain() && self.layers.is_none() && self.detail.is_none()
    }

    /// Every texture this surface reads, the detail's left out (it is the
    /// draw's).
    pub fn sprites(&self) -> impl Iterator<Item = SpriteId> + '_ {
        let maps = [self.maps.normal, self.maps.orm, self.maps.height];
        maps.into_iter()
            .filter(|s| *s != NO_MAP)
            .chain(self.layers.iter().flat_map(|l| l.sprites()))
    }

    /// `p` drawn with this surface. Where the renderer draws none, `p` as it
    /// is, with this surface's detail layer if it names one.
    pub fn over(&self, r: &mut dyn Renderer, p: &ModelParams) -> ModelParams {
        let id = r.surface(self);
        ModelParams {
            layers: if id.is_none() { p.layers } else { id },
            detail: self.detail.or(p.detail),
            ..*p
        }
    }

    /// The set as bytes, little endian: what a baked scene and an exported
    /// one hold ([`unpack`](Self::unpack) reads them).
    ///
    /// | Bytes | What |
    /// |---|---|
    /// | 0 | 1 layers, 2 parallax, 4 palette, 8 detail |
    /// | 1..4 | the normal's scale, gloss, metal |
    /// | 4..16 | normal, orm, height (`u32` each) |
    /// | 16, 17, 18..20 | relief, the parallax's steps and depth |
    /// | 20..24, 24 | its fade (two `u16`), its flags |
    /// | 25, 28..32 | the detail's scale and sprite |
    /// | 32..36, 36..52 | the palette and its four tints |
    /// | 52..60 | the layers' control, its scale, relief, flags (1 untile, 2 vertex weights) |
    /// | 60..100 | four slots: sprite, scale, turn, blend (0 = empty), sharpness, 0 |
    /// | 100..104 | zero |
    pub const fn pack(&self) -> [u8; SURFACE_SET_BYTES] {
        let mut b = [0u8; SURFACE_SET_BYTES];
        b[1] = self.maps.normal_scale_64;
        b[2] = self.maps.gloss;
        b[3] = self.maps.metal;
        put(&mut b, 4, &self.maps.normal.0.to_le_bytes());
        put(&mut b, 8, &self.maps.orm.0.to_le_bytes());
        put(&mut b, 12, &self.maps.height.0.to_le_bytes());
        b[16] = self.maps.relief_mm;
        if let Some(p) = self.parallax {
            b[0] |= HAS_PARALLAX;
            b[17] = p.steps;
            put(&mut b, 18, &p.depth_mm.to_le_bytes());
            put(&mut b, 20, &p.fade_dm[0].to_le_bytes());
            put(&mut b, 22, &p.fade_dm[1].to_le_bytes());
            b[24] = p.flags;
        }
        if let Some(d) = self.detail {
            b[0] |= HAS_DETAIL;
            b[25] = d.scale_log2;
            put(&mut b, 28, &d.sprite.0.to_le_bytes());
        }
        if let Some(p) = self.palette {
            b[0] |= HAS_PALETTE;
            put(&mut b, 32, &p.id.0.to_le_bytes());
            let mut i = 0;
            while i < 4 {
                let c = p.tints[i];
                put(&mut b, 36 + i * 4, &[c.r, c.g, c.b, c.a]);
                i += 1;
            }
        }
        if let Some(l) = self.layers {
            b[0] |= HAS_LAYERS;
            put(&mut b, LAYERS_AT, &l.mask.0.to_le_bytes());
            put(&mut b, LAYERS_AT + 4, &l.mask_scale_256.to_le_bytes());
            b[LAYERS_AT + 6] = l.relief_mm;
            b[LAYERS_AT + 7] = l.untile as u8 | (l.vertex_weights as u8) << 1 | (l.wets as u8) << 2;
            let mut i = 0;
            while i < MAX_SLOTS {
                let slot = if i < l.layers.len() {
                    l.layers[i]
                } else {
                    l.fourth
                };
                if let Some(s) = slot {
                    let at = SLOTS_AT + i * SLOT_BYTES;
                    put(&mut b, at, &s.sprite.0.to_le_bytes());
                    put(&mut b, at + 4, &s.scale_256.to_le_bytes());
                    b[at + 6] = s.turn_256;
                    b[at + 7] = s.blend.code() as u8;
                    if let LayerBlend::Height { sharpness } = s.blend {
                        b[at + 8] = sharpness;
                    }
                    b[at + 9] = s.projection.code();
                }
                i += 1;
            }
        }
        b
    }

    /// The set [`pack`](Self::pack) wrote. Any bytes give a set: a blend it
    /// doesn't know is an empty slot.
    pub fn unpack(b: &[u8; SURFACE_SET_BYTES]) -> Surface {
        let u16_at = |at: usize| u16::from_le_bytes([b[at], b[at + 1]]);
        let sprite = |at: usize| SpriteId(u32_at(b, at));
        let has = |flag: u8| b[0] & flag != 0;
        let slot = |i: usize| {
            let at = SLOTS_AT + i * SLOT_BYTES;
            let blend = match b[at + 7] {
                1 => LayerBlend::Height {
                    sharpness: b[at + 8],
                },
                2 => LayerBlend::Overlay,
                3 => LayerBlend::Multiply,
                _ => return None,
            };
            Some(SurfaceLayer {
                sprite: sprite(at),
                scale_256: u16_at(at + 4),
                turn_256: b[at + 6],
                blend,
                projection: Projection::from_code(b[at + 9]),
            })
        };
        Surface {
            maps: SurfaceMaps {
                normal: sprite(4),
                orm: sprite(8),
                height: sprite(12),
                normal_scale_64: b[1],
                gloss: b[2],
                metal: b[3],
                relief_mm: b[16],
            },
            layers: has(HAS_LAYERS).then(|| SurfaceLayers {
                mask: sprite(LAYERS_AT),
                mask_scale_256: u16_at(LAYERS_AT + 4),
                layers: core::array::from_fn(slot),
                fourth: slot(3),
                wets: b[LAYERS_AT + 7] & 4 != 0,
                relief_mm: b[LAYERS_AT + 6],
                untile: b[LAYERS_AT + 7] & 1 != 0,
                vertex_weights: b[LAYERS_AT + 7] & 2 != 0,
            }),
            parallax: has(HAS_PARALLAX).then(|| Parallax {
                depth_mm: u16_at(18),
                steps: b[17],
                fade_dm: [u16_at(20), u16_at(22)],
                flags: b[24],
            }),
            palette: has(HAS_PALETTE).then(|| PaletteRef {
                id: PaletteId(u32_at(b, 32)),
                tints: core::array::from_fn(|i| {
                    let c = &b[36 + i * 4..40 + i * 4];
                    Color::rgba(c[0], c[1], c[2], c[3])
                }),
            }),
            detail: has(HAS_DETAIL).then(|| DetailTexture {
                sprite: sprite(28),
                scale_log2: b[25],
            }),
        }
    }
}

impl Default for Surface {
    fn default() -> Self {
        Surface::NONE
    }
}

const fn put(b: &mut [u8; SURFACE_SET_BYTES], at: usize, from: &[u8]) {
    let mut i = 0;
    while i < from.len() {
        b[at + i] = from[i];
        i += 1;
    }
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// The surfaces of a scene: [`Surface::pack`] after [`Surface::pack`], which
/// the nodes' surface blocks name by their place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SurfaceSets<'a>(&'a [u8]);

impl<'a> SurfaceSets<'a> {
    /// A scene without any.
    pub const NONE: SurfaceSets<'static> = SurfaceSets(&[]);

    /// Over the bytes of a table (a part of a set at its end is not read).
    pub const fn new(bytes: &'a [u8]) -> SurfaceSets<'a> {
        SurfaceSets(bytes)
    }

    pub const fn len(&self) -> usize {
        self.0.len() / SURFACE_SET_BYTES
    }

    pub const fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The set in place `i`.
    pub fn get(&self, i: usize) -> Option<Surface> {
        let (sets, _) = self.0.as_chunks::<SURFACE_SET_BYTES>();
        sets.get(i).map(Surface::unpack)
    }

    pub fn iter(&self) -> impl Iterator<Item = Surface> + 'a {
        let (sets, _) = self.0.as_chunks::<SURFACE_SET_BYTES>();
        sets.iter().map(Surface::unpack)
    }
}

/// The normal of one texel of a height field, as the red and green of a
/// normal map (glTF's: red to the right, green up the picture).
///
/// `h(x, y)` is the height at a texel, 0..=1, rows going down; it is asked
/// one texel around, so the caller decides what is past the edges (a
/// repeating texture wraps). `span_over_texel` is how high a height of 1 is
/// over how wide a texel is, both in the same unit.
///
/// The slopes are Sobel's, and the square root is the core's: the same
/// heights give the same bytes on every machine.
pub fn normal_from_height(
    h: &dyn Fn(i32, i32) -> f32,
    x: i32,
    y: i32,
    span_over_texel: f32,
) -> [u8; 2] {
    let at = |dx: i32, dy: i32| h(x + dx, y + dy);
    let side = |dx: i32| at(dx, -1) + 2.0 * at(dx, 0) + at(dx, 1);
    let row = |dy: i32| at(-1, dy) + 2.0 * at(0, dy) + at(1, dy);
    // Rise per texel to the right and down the picture.
    let right = (side(1) - side(-1)) * (span_over_texel / 8.0);
    let down = (row(1) - row(-1)) * (span_over_texel / 8.0);
    let len = sqrt(1.0 + right * right + down * down);
    [-right, down].map(|v| crate::mip::encode_unit(v / len))
}

#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub use reference::*;

/// What `surface.wgsl` computes at a pixel, on the CPU. Left out of the
/// consoles' builds, which draw no maps.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
mod reference {
    use super::{Parallax, SurfaceMaps};
    use crate::layers::{self, Blended, MAX_LAYERS, SurfaceLayers, Texel};
    use crate::math::{Vec2, Vec3};
    use crate::math3d::sqrt;
    use crate::quality::SurfaceSetting;

    /// The directions of a texture on a surface, at a point.
    #[derive(Clone, Copy, PartialEq, Debug)]
    pub struct Frame {
        /// Where `u` grows.
        pub t: Vec3,
        /// Up the picture (`v` grows down it).
        pub b: Vec3,
        /// The surface's own direction, unit.
        pub n: Vec3,
        /// How much `u` and `v` change per metre along `t` and `b`.
        pub per_m: Vec2,
        /// The texture has an area here. Without one no map tilts anything.
        pub ok: bool,
    }

    /// The smallest sine between a texture coordinate's changes along the two
    /// directions a frame is made from: under it they are one line. (Not an
    /// area: a map over a kilometre seen close changes by 1e-7 a pixel.)
    const MIN_SINE: f32 = 1e-5;

    /// The frame of a flat triangle: its corners and their texture
    /// coordinates. A flat triangle's rates of change are the same at every
    /// pixel, so this is the shader's frame.
    pub fn frame(world: [Vec3; 3], uv: [Vec2; 3], n: Vec3) -> Frame {
        let duv = |i: usize| Vec2::new(uv[i].x - uv[0].x, uv[i].y - uv[0].y);
        frame_from(world[1] - world[0], world[2] - world[0], duv(1), duv(2), n)
    }

    /// The frame from how the place and the texture coordinate change along
    /// two directions of the surface (the screen's, in the shader): `dpx` and
    /// `duvx` along one, `dpy` and `duvy` along the other. `n` may have any
    /// length.
    ///
    /// The two directions of the picture are solved apart, so mirrored and
    /// turned coordinates need nothing more.
    pub fn frame_from(dpx: Vec3, dpy: Vec3, duvx: Vec2, duvy: Vec2, n: Vec3) -> Frame {
        let none = Frame {
            t: Vec3::ZERO,
            b: Vec3::ZERO,
            n: Vec3::ZERO,
            per_m: Vec2::new(0.0, 0.0),
            ok: false,
        };
        let det = duvx.x * duvy.y - duvx.y * duvy.x;
        let n2 = n.dot(n);
        let long = |d: Vec2| sqrt(d.x * d.x + d.y * d.y);
        if !(det.abs() > MIN_SINE * long(duvx) * long(duvy) && n2 > 1e-8) {
            return none;
        }
        let n = n * (1.0 / sqrt(n2));
        let pu = (dpx * duvy.y - dpy * duvx.y) * (1.0 / det);
        let pv = (dpy * duvx.x - dpx * duvy.x) * (1.0 / det);
        let pu = pu - n * n.dot(pu);
        let pv = pv - n * n.dot(pv);
        let (lu, lv) = (sqrt(pu.dot(pu)), sqrt(pv.dot(pv)));
        if !(lu > 1e-12 && lv > 1e-12) {
            return none;
        }
        Frame {
            t: pu * (1.0 / lu),
            b: pv * (-1.0 / lv),
            n,
            per_m: Vec2::new(1.0 / lu, 1.0 / lv),
            ok: true,
        }
    }

    /// The slope a normal map's texel (`rg`, 0..=1) gives a surface, as a
    /// gradient ([`normal`]).
    pub fn normal_gradient(rg: [f32; 2], scale: f32, f: &Frame) -> Vec3 {
        if !f.ok {
            return Vec3::ZERO;
        }
        let [x, y] = rg.map(|v| (v * 255.0 - 128.0) / 127.0 * scale);
        let z = sqrt((1.0 - x * x - y * y).max(1.0 / 16384.0));
        (f.t * x + f.b * y) * (-1.0 / z)
    }

    /// The slope of a height (already in metres) from how it changes along
    /// the same two directions as the place: the layers' relief
    /// ([`crate::SurfaceLayers::relief_mm`]), as a gradient.
    pub fn height_gradient(dpx: Vec3, dpy: Vec3, dhx: f32, dhy: f32, n: Vec3) -> Vec3 {
        let n = n * (1.0 / sqrt(n.dot(n)).max(1e-12));
        let r1 = dpy.cross(n);
        let r2 = n.cross(dpx);
        let det = dpx.dot(r1);
        if det.abs() < 1e-20 {
            return Vec3::ZERO;
        }
        (r1 * dhx + r2 * dhy) * (1.0 / det)
    }

    /// The surface's direction under every slope on it: they add up before
    /// the direction is made unit again, so a fine one rides a coarse one.
    pub fn normal(n: Vec3, gradients: &[Vec3]) -> Vec3 {
        let n = n * (1.0 / sqrt(n.dot(n)).max(1e-12));
        let m = gradients.iter().fold(n, |m, g| m - *g);
        m * (1.0 / sqrt(m.dot(m)).max(1e-12))
    }

    /// How a pixel takes the light.
    #[derive(Clone, Copy, PartialEq, Debug)]
    pub struct Shaded {
        pub gloss: f32,
        pub metal: f32,
        /// What is left of the ambient light.
        pub occlusion: f32,
    }

    /// From the packed map's texel (0..=1), or from the draw's own gloss and
    /// metal without one.
    pub fn shaded(maps: &SurfaceMaps, orm: Option<[f32; 3]>, gloss: u8, metal: u8) -> Shaded {
        let part = |v: u8| f32::from(v) / 255.0;
        match orm {
            Some([o, r, m]) => Shaded {
                gloss: (1.0 - r) * part(maps.gloss),
                metal: m * part(maps.metal),
                occlusion: o,
            },
            None => Shaded {
                gloss: part(gloss),
                metal: part(metal),
                occlusion: 1.0,
            },
        }
    }

    /// The base tier's light on a tilted, occluded pixel over what its
    /// vertices were lit by: they hold ambient `amb` (of 1) and the sun on
    /// `n`, the pixel wants `sun` of the sun on `nr` (unit: what the height's
    /// own shadow and its metal leave of it) and `occlusion` of the ambient.
    /// Kept within 0..=2, as the layers' relief is.
    pub fn base_gain(n: Vec3, nr: Vec3, to_sun: Vec3, amb: f32, occlusion: f32, sun: f32) -> f32 {
        let n = n * (1.0 / sqrt(n.dot(n)).max(1e-12));
        let d0 = n.dot(to_sun).max(0.0);
        let d1 = nr.dot(to_sun).max(0.0) * sun;
        let was = (amb + (1.0 - amb) * d0).max(0.05);
        ((amb * occlusion + (1.0 - amb) * d1) / was).clamp(0.0, 2.0)
    }

    // --- parallax (issue #366, ADR 0122) -------------------------------------

    /// How far into its fade a point `dist` from the eye is: 0 before, 1 gone.
    /// At 1 nothing of the march runs.
    pub fn fade_of(p: &Parallax, dist: f32) -> f32 {
        let (start, end) = p.fade();
        ((dist - start) / (end - start).max(1e-3)).clamp(0.0, 1.0)
    }

    /// The samples of a march: all `steps` where the view grazes (`ndv` = 0),
    /// a quarter facing the surface (`ndv` = 1), fewer as the depth shrinks
    /// with the fade `t`.
    pub fn steps_for(steps: u8, ndv: f32, t: f32) -> u32 {
        let most = f32::from(steps.clamp(Parallax::MIN_STEPS, Parallax::MAX_STEPS));
        let n = (most + (most * 0.25 - most) * ndv.clamp(0.0, 1.0)) * (1.0 - t);
        let whole = n as u32;
        let up = whole + u32::from((whole as f32) < n);
        up.clamp(u32::from(Parallax::MIN_STEPS), most as u32)
    }

    /// The view (or the sun) in a frame: along the picture, up it, and out of
    /// the surface, the last never under [`Parallax::MIN_VIEW_Z`] (a back
    /// face counts as its front).
    fn in_frame(f: &Frame, v: Vec3) -> Vec3 {
        Vec3::new(
            v.dot(f.t),
            v.dot(f.b),
            v.dot(f.n).abs().max(Parallax::MIN_VIEW_Z),
        )
    }

    /// How the texture coordinate moves per unit of the way down along the
    /// ray of `v` (in the frame), for a depth `depth`: `v` is up, so the
    /// coordinate goes against it; and the picture's rows go down. `t` and
    /// `b` are at a right angle only on a picture that is not sheared: the
    /// ray's way over the surface is split between them (their dual basis).
    fn along(f: &Frame, v: Vec3, depth: f32) -> Vec2 {
        let c = f.t.dot(f.b);
        let apart = (1.0 - c * c).max(1e-4);
        let (x, y) = ((v.x - c * v.y) / apart, (v.y - c * v.x) / apart);
        Vec2::new(-x * f.per_m.x * depth, y * f.per_m.y * depth)
    }

    /// Where a pixel's ray meets the surface.
    #[derive(Clone, Copy, PartialEq, Debug)]
    pub struct Hit {
        /// Where the textures are read.
        pub uv: Vec2,
        /// The ray's height there, 1 the face, 0 the deepest.
        pub height: f32,
        /// Samples of the height taken.
        pub steps: u32,
        /// How far past the flat face the point is along the view ray.
        pub lift: f32,
    }

    /// The march (or the one shift, at `Low`) of the view ray from `uv`, as
    /// the shader does it. `height` is the surface's height at a coordinate,
    /// 0..=1 (the height map, or [`march_height`] of its layers); `v` is the
    /// unit direction from the point to the eye and `dist` how far the eye
    /// is. Past the fade, at `Off`, and without a frame, nothing is sampled.
    /// `left` is the share of the depth left to the march here
    /// ([`Mesh::march_weight`](crate::render3d::Mesh) over 255; 1 but along
    /// the strip of `relief_edges`, whose vertices have moved by the rest).
    #[allow(clippy::too_many_arguments)]
    pub fn march(
        height: &dyn Fn(Vec2) -> f32,
        uv: Vec2,
        f: &Frame,
        v: Vec3,
        p: &Parallax,
        left: f32,
        dist: f32,
        level: SurfaceSetting,
    ) -> Hit {
        let flat = Hit {
            uv,
            height: 1.0,
            steps: 0,
            lift: 0.0,
        };
        let t = fade_of(p, dist);
        if !f.ok || t >= 1.0 || level == SurfaceSetting::Off || p.depth_mm == 0 || left <= 0.0 {
            return flat;
        }
        let depth = p.depth() * (1.0 - t) * left;
        let view = in_frame(f, v);
        if level == SurfaceSetting::Low {
            // Offset limiting (Welsh 2004): the shift of the one height here,
            // never further than the depth.
            let h = height(uv);
            let d = along(f, view, depth);
            return Hit {
                uv: Vec2::new(uv.x + d.x * (1.0 - h), uv.y + d.y * (1.0 - h)),
                height: h,
                steps: 1,
                lift: (1.0 - h) * depth,
            };
        }
        let n = steps_for(p.steps, view.z, t);
        let full = along(f, view, depth / view.z);
        let at = |d: f32| Vec2::new(uv.x + full.x * d, uv.y + full.y * d);
        let mut last = 0.0;
        // How far the surface lies under the ray at the last sample.
        let mut last_gap = 1.0 - height(uv);
        let mut steps = 1;
        let mut found = 0.0;
        if last_gap > 0.0 {
            for i in 1..=n {
                let d = i as f32 / n as f32;
                let gap = (1.0 - height(at(d))) - d;
                steps += 1;
                if gap <= 0.0 {
                    // The secant between the two samples around the hit.
                    let w = last_gap / (last_gap - gap).max(1e-6);
                    found = last + (d - last) * w;
                    break;
                }
                (last, last_gap) = (d, gap);
                found = d;
            }
        }
        Hit {
            uv: at(found),
            height: 1.0 - found,
            steps,
            lift: found * depth / view.z,
        }
    }

    /// What of the sun reaches the point a march found, 0..=1: the march up
    /// from it toward the sun ([`Parallax::SHADOW_STEPS`] samples), where the
    /// surface faces the sun. It fades with the depth.
    pub fn self_shadow(
        height: &dyn Fn(Vec2) -> f32,
        hit: &Hit,
        f: &Frame,
        to_sun: Vec3,
        p: &Parallax,
        left: f32,
        dist: f32,
    ) -> f32 {
        let t = fade_of(p, dist);
        let deep = 1.0 - hit.height;
        if !f.ok || t >= 1.0 || left <= 0.0 || deep <= 0.0 || f.n.dot(to_sun) <= 0.0 {
            return 1.0;
        }
        let sun = in_frame(f, to_sun);
        // (Toward the sun: against `along`, which goes down the ray.)
        let full = along(f, sun, -p.depth() * (1.0 - t) * left / sun.z);
        let mut over = 0.0f32;
        for k in 1..=Parallax::SHADOW_STEPS {
            let rise = deep * k as f32 / Parallax::SHADOW_STEPS as f32;
            let uv = Vec2::new(hit.uv.x + full.x * rise, hit.uv.y + full.y * rise);
            over = over.max(height(uv) - (hit.height + rise));
        }
        1.0 - (over * Parallax::SHADOW_SHARPNESS).clamp(0.0, 1.0) * (1.0 - t)
    }

    /// The depth (`1 - near / z`) of the point `lift` further along the view
    /// ray than a fragment at depth `d`, `dist` from the eye: what
    /// `write_depth` writes.
    pub fn depth_after(d: f32, lift: f32, dist: f32) -> f32 {
        1.0 - (1.0 - d) / (1.0 + lift / dist.max(1e-6))
    }

    /// Which of the base (0) and the slots (1 to 3) the march of a layered
    /// surface reads at every step: the two that weigh most here, of those
    /// that weigh at all. The others keep the height they have at the pixel.
    /// `weights` are the control's (times the vertex color, where it weighs);
    /// `on` says which slots hold a layer.
    pub fn march_reads(weights: [f32; MAX_LAYERS], on: [bool; MAX_LAYERS]) -> [bool; 4] {
        let mut w = [0.0; 4];
        for i in 0..MAX_LAYERS {
            if on[i] {
                w[i + 1] = weights[i].clamp(0.0, 1.0);
            }
        }
        // What the slots leave of the base.
        w[0] = 1.0 - w[1].max(w[2]).max(w[3]);
        let mut read = [false; 4];
        for _ in 0..2 {
            let mut best = 4;
            for i in 0..4 {
                if !read[i] && w[i] > 0.0 && (best == 4 || w[i] > w[best]) {
                    best = i;
                }
            }
            if best < 4 {
                read[best] = true;
            }
        }
        read
    }

    /// The blended height the march of a layered surface follows:
    /// `heights[0]` the base's luma, `heights[i + 1]` slot `i`'s alpha, each
    /// blended by its weight as [`layers::shade`] blends them.
    pub fn march_height(l: &SurfaceLayers, weights: [f32; MAX_LAYERS], heights: [f32; 4]) -> f32 {
        let mut s = Blended {
            rgb: [0.0; 3],
            height: heights[0],
        };
        for (i, layer) in l.layers.iter().enumerate() {
            if let Some(layer) = layer {
                let t = Texel::new(0.0, 0.0, 0.0, heights[i + 1]);
                s = layers::layer_over(s, t, weights[i], layer.blend);
            }
        }
        s.height
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::math::{Vec2, Vec3};

    #[test]
    fn a_slope_gives_its_normal_with_green_up() {
        let flat = normal_from_height(&|_, _| 0.5, 3, 3, 10.0);
        assert_eq!(flat, [128, 128]);
        // One unit of rise a texel to the right: 45 degrees, leaning left.
        let right = normal_from_height(&|x, _| x as f32 * 0.1, 0, 0, 10.0);
        assert_eq!(right, [38, 128]);
        // Rising down the picture: the normal leans up it, where green is.
        let down = normal_from_height(&|_, y| y as f32 * 0.1, 0, 0, 10.0);
        assert_eq!(down, [128, 218]);
    }

    fn close(a: Vec3, b: Vec3) {
        let d = a - b;
        assert!(d.dot(d) < 1e-6, "{a:?}, not {b:?}");
    }

    /// A wall facing -Z, its picture upright: u to the right (+X), v down.
    const WALL: [Vec3; 3] = [
        Vec3::new(0.0, 2.0, 0.0),
        Vec3::new(2.0, 2.0, 0.0),
        Vec3::new(0.0, 0.0, 0.0),
    ];
    const OUT: Vec3 = Vec3::new(0.0, 0.0, -1.0);

    fn uvs(f: impl Fn(f32, f32) -> (f32, f32)) -> [Vec2; 3] {
        [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0)].map(|(u, v)| {
            let (u, v) = f(u, v);
            Vec2::new(u, v)
        })
    }

    #[test]
    fn the_frame_follows_mirrored_and_turned_pictures() {
        let (x, y) = (Vec3::new(1.0, 0.0, 0.0), Vec3::new(0.0, 1.0, 0.0));
        let plain = frame(WALL, uvs(|u, v| (u, v)), OUT);
        assert!(plain.ok);
        close(plain.t, x);
        close(plain.b, y);
        assert!((plain.per_m.x - 0.5).abs() < 1e-5, "{:?}", plain.per_m);
        let mirrored = frame(WALL, uvs(|u, v| (-u, v)), OUT);
        close(mirrored.t, -x);
        close(mirrored.b, y);
        // A quarter turn: u runs down the wall, v to its left.
        let turned = frame(WALL, uvs(|u, v| (v, -u)), OUT);
        close(turned.t, -y);
        close(turned.b, x);
        // A mirrored tile twice as wide.
        let wide = frame(WALL, uvs(|u, v| (v * 0.5, u)), OUT);
        close(wide.t, -y);
        close(wide.b, -x);
        assert!((wide.per_m.x - 0.25).abs() < 1e-5, "{:?}", wide.per_m);
        // One seen close, or spread over kilometres, as any other.
        for k in [1e-3, 1e-7, 1e-12] {
            let close_up = frame(WALL, uvs(|u, v| (v * k, -u * k)), OUT);
            assert!(close_up.ok, "{k}");
            close(close_up.t, -y);
            close(close_up.b, x);
        }
        // No picture, no frame, and none in one that is a line.
        assert!(!frame(WALL, uvs(|u, v| (u + v, 2.0 * (u + v))), OUT).ok);
        assert!(!frame(WALL, uvs(|_, _| (0.5, 0.5)), OUT).ok);
        assert!(!frame(WALL, uvs(|u, v| (u, v)), Vec3::ZERO).ok);
    }

    #[test]
    fn a_normal_map_tilts_as_the_height_it_came_from() {
        // A ramp rising 1 in 4 to the right, over a wall 2 m wide.
        let slope = 0.25;
        let rg = normal_from_height(&|x, _| x as f32, 0, 0, slope);
        let f = frame(WALL, uvs(|u, v| (u, v)), OUT);
        let map = normal_gradient(rg.map(|v| f32::from(v) / 255.0), 1.0, &f);
        let (dpx, dpy) = (WALL[1] - WALL[0], WALL[2] - WALL[0]);
        let height = height_gradient(dpx, dpy, slope * 2.0, 0.0, OUT);
        let (a, b) = (normal(OUT, &[map]), normal(OUT, &[height]));
        assert!((a.dot(b)).acos().to_degrees() < 0.3, "{a:?} {b:?}");
        // Rising to the right leans to the left.
        assert!(a.x < -0.2 && a.z < 0.0, "{a:?}");
        // Twice the strength, twice the slope; none, none.
        let twice = normal(OUT, &[map, map]);
        assert!((twice.x / twice.z - 2.0 * a.x / a.z).abs() < 1e-4);
        close(normal(OUT, &[]), OUT);
    }

    #[test]
    fn a_flat_texel_is_flat_to_the_bit() {
        let f = frame(WALL, uvs(|u, v| (u, v)), OUT);
        let flat = [128.0 / 255.0; 2];
        let g = normal_gradient(flat, 4.0, &f);
        assert!(g.dot(g) < 1e-10, "{g:?}");
    }

    #[test]
    fn occlusion_takes_the_ambient_and_leaves_the_sun() {
        let sun = Vec3::new(0.0, 0.0, -1.0);
        let open = base_gain(OUT, OUT, sun, 0.25, 1.0, 1.0);
        // (The core's square root is good to a few millionths.)
        assert!((open - 1.0).abs() < 1e-5, "{open}");
        // In full sun the half-closed pixel loses half of a quarter.
        let closed = base_gain(OUT, OUT, sun, 0.25, 0.5, 1.0);
        assert!((closed - 0.875).abs() < 1e-5, "{closed}");
        // Turned from the sun, half of all it has.
        let away = Vec3::new(0.0, 0.0, 1.0);
        let dark = base_gain(OUT, OUT, away, 0.25, 0.5, 1.0);
        assert!((dark - 0.5).abs() < 1e-5, "{dark}");
        let maps = SurfaceMaps {
            gloss: 51,
            ..SurfaceMaps::NONE
        };
        let s = shaded(&maps, Some([0.3, 0.6, 0.8]), 255, 0);
        assert!((s.gloss - 0.08).abs() < 1e-6 && (s.metal - 0.8).abs() < 1e-6);
        assert_eq!(s.occlusion, 0.3);
        assert_eq!(shaded(&maps, None, 255, 0).gloss, 1.0);
    }
}
