//! Surface palettes (issue #367, ADR 0123): `[palettes.<name>]` reads
//! `assets/surfaces/<name>.palette.ron` (`trino_scene::palette`) and its
//! textures, and makes:
//!
//! - on the PC and the Web, a `TPAL` blob (`trino_core::palette`) and the
//!   layers of two texture arrays, color and maps (normal x and y,
//!   roughness, height), every layer one texture of one size, format and
//!   mip chain;
//! - for a model that names the palette, on the consoles, each surface's
//!   mean color in the vertex colors and its tint group in `SLOT`
//!   ([`PaletteBake::console`]).
//!
//! A layer is a blob to every loader, under `surfaces/<name>/color/<i>` or
//! `surfaces/<name>/maps/<i>` (the dirt: `surfaces/<name>/dirt`): a `TBCS`
//! file on the PC
//! (`crate::texture::bc::BlockSprite`), a KTX2 file on the Web. A palette
//! is in the `boot` group.

use std::path::Path;

use trino_core::access::color::{to_linear, to_srgb};
use trino_core::mip::MipAlpha;
use trino_core::palette::{
    ENTRY_BYTES, HEADER, MAX_TINTS, PALETTE_MAGIC, PALETTE_VERSION, array_layers, blob_len,
};
use trino_scene::palette::PaletteDef;

use crate::manifest::{Manifest, ModelDecl, Platform};
use crate::record::chain;
use crate::resolve::resolve_source;
use crate::texture::bc::{BcFormat, BlockSprite, Traits};
use crate::texture::{Ktx2Mode, ktx2};

/// The largest side of a palette's layers.
const MAX_SIDE: u32 = 4096;

/// A surface's maps where its texture has none: a flat normal, matte, level.
const FLAT: [u8; 4] = [128, 128, 255, 128];

/// What the mips of the maps average. The maps are numbers, not colors, and
/// their alpha is a height, so no channel weighs another.
// `MipAlpha::Linear` (a plain mean of the stored values) arrives with the
// surface maps (ADR 0121); this is the one place to change.
fn maps_mip() -> MipAlpha {
    MipAlpha::Data
}

/// The palette `logical` (`surfaces/<name>`) of `manifest`, parsed and
/// validated, and its file relative to `assets/`.
pub fn load_def(
    assets_root: &Path,
    manifest: &Manifest,
    logical: &str,
) -> Result<(PaletteDef, String), String> {
    let decl = logical
        .strip_prefix("surfaces/")
        .and_then(|n| manifest.palettes.get(n))
        .ok_or_else(|| format!("`{logical}` is not a palette of the manifest"))?;
    let path = assets_root.join(&decl.file);
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("`{logical}`: {}: {e}", path.display()))?;
    let def =
        PaletteDef::from_ron(&text).map_err(|e| format!("`{logical}`: {}: {e}", path.display()))?;
    Ok((def, decl.file.clone()))
}

fn sprite_file<'a>(manifest: &'a Manifest, sprite: &str) -> Result<&'a str, String> {
    sprite
        .strip_prefix("sprites/")
        .and_then(|n| manifest.sprites.get(n))
        .map(|d| d.file.as_str())
        .ok_or_else(|| format!("`{sprite}` is not a sprite of the manifest"))
}

/// A sprite's master as `platform` reads it: width, height, RGBA8.
fn master(
    assets_root: &Path,
    manifest: &Manifest,
    platform: Platform,
    sprite: &str,
) -> Result<(u32, u32, Vec<u8>), String> {
    let file = sprite_file(manifest, sprite)?;
    let path = resolve_source(assets_root, platform, file)?;
    crate::bake::decode_png(&path)
}

/// Every file the palette `logical` reads for `platform`, relative to
/// `assets/`, for the bake's record. `None`: it can't be told (the bake
/// runs and says why).
pub(crate) fn inputs(
    assets_root: &Path,
    manifest: &Manifest,
    platform: Platform,
    logical: &str,
) -> Option<Vec<String>> {
    let (def, file) = load_def(assets_root, manifest, logical).ok()?;
    let mut out = vec![file];
    for sprite in def.entry_sprites().chain(def.dirt.as_deref()) {
        out.extend(chain(
            assets_root,
            platform,
            sprite_file(manifest, sprite).ok()?,
        )?);
    }
    Some(out)
}

/// The declared file of every sprite the palette names: part of what the
/// bake's record must see change.
pub(crate) fn sprite_files(assets_root: &Path, manifest: &Manifest, logical: &str) -> Vec<String> {
    let Ok((def, _)) = load_def(assets_root, manifest, logical) else {
        return Vec::new();
    };
    def.entry_sprites()
        .chain(def.dirt.as_deref())
        .filter_map(|s| sprite_file(manifest, s).ok().map(str::to_string))
        .collect()
}

/// A palette's textures, read and checked: one RGBA8 image per entry in
/// each array, all of one size.
pub struct Textures {
    pub width: u32,
    pub height: u32,
    /// Opaque.
    pub color: Vec<Vec<u8>>,
    /// Normal x and y, roughness, height.
    pub maps: Vec<Vec<u8>>,
    /// The dirt pattern, of a size of its own: width, height, RGBA8.
    pub dirt: Option<(u32, u32, Vec<u8>)>,
}

fn same_size(what: &str, sprite: &str, (w, h): (u32, u32), want: (u32, u32)) -> Result<(), String> {
    if (w, h) == want {
        return Ok(());
    }
    Err(format!(
        "{what}: `{sprite}` is {w}×{h} and the palette's layers are {}×{} (the first entry's \
         color): every texture of a palette has one size",
        want.0, want.1
    ))
}

/// Read the textures of `def`, naming the entry whose size differs.
pub fn textures(
    assets_root: &Path,
    manifest: &Manifest,
    platform: Platform,
    logical: &str,
    def: &PaletteDef,
) -> Result<Textures, String> {
    let read = |sprite: &str, what: &str| {
        master(assets_root, manifest, platform, sprite).map_err(|e| format!("{what}: {e}"))
    };
    let mut out = Textures {
        width: 0,
        height: 0,
        color: Vec::new(),
        maps: Vec::new(),
        dirt: None,
    };
    for (i, e) in def.entries.iter().enumerate() {
        let what = |field: &str| format!("`{logical}`: entries[{i}] `{}` {field}", e.name);
        let (w, h, mut color) = read(&e.color, &what("color"))?;
        if i == 0 {
            if !trino_core::mip::chainable(w, h) || w > MAX_SIDE || h > MAX_SIDE {
                return Err(format!(
                    "{}: `{}` is {w}×{h}: a palette's layers are powers of two from 4 to \
                     {MAX_SIDE}",
                    what("color"),
                    e.color
                ));
            }
            (out.width, out.height) = (w, h);
        }
        let size = (out.width, out.height);
        same_size(&what("color"), &e.color, (w, h), size)?;
        for p in color.as_chunks_mut::<4>().0 {
            p[3] = 255;
        }
        out.color.push(color);

        let part = |field: &str, sprite: &Option<String>| -> Result<Option<Vec<u8>>, String> {
            let Some(sprite) = sprite else {
                return Ok(None);
            };
            let (w, h, rgba) = read(sprite, &what(field))?;
            same_size(&what(field), sprite, (w, h), size)?;
            Ok(Some(rgba))
        };
        let maps = match part("maps", &e.maps)? {
            Some(packed) => packed,
            None => {
                let normal = part("normal", &e.normal)?;
                let orm = part("orm", &e.orm)?;
                let height = part("height", &e.height)?;
                let texels = (size.0 * size.1) as usize;
                let mut packed = Vec::with_capacity(texels * 4);
                for t in 0..texels {
                    let at = |src: &Option<Vec<u8>>, c: usize, flat: u8| {
                        src.as_ref().map_or(flat, |s| s[t * 4 + c])
                    };
                    packed.extend_from_slice(&[
                        at(&normal, 0, FLAT[0]),
                        at(&normal, 1, FLAT[1]),
                        // Occlusion, roughness, metal: the green one.
                        at(&orm, 1, FLAT[2]),
                        at(&height, 0, FLAT[3]),
                    ]);
                }
                packed
            }
        };
        out.maps.push(maps);
    }
    if let Some(sprite) = &def.dirt {
        let what = format!("`{logical}`: dirt");
        let (w, h, rgba) = read(sprite, &what)?;
        if !trino_core::mip::chainable(w, h) || w > MAX_SIDE || h > MAX_SIDE {
            return Err(format!(
                "{what}: `{sprite}` is {w}×{h}: powers of two from 4 to {MAX_SIDE}"
            ));
        }
        out.dirt = Some((w, h, rgba));
    }
    Ok(out)
}

/// The mean color of an image, averaged in linear light and encoded back.
pub fn mean_color(rgba: &[u8]) -> [u8; 3] {
    let mut sum = [0.0f64; 3];
    for p in rgba.as_chunks::<4>().0 {
        for c in 0..3 {
            sum[c] += to_linear(p[c]) as f64;
        }
    }
    let n = (rgba.len() / 4).max(1) as f64;
    sum.map(|s| to_srgb((s / n) as f32))
}

/// The logical path of layer `i` of an array (`color` or `maps`).
pub fn layer_name(logical: &str, array: &str, i: usize) -> String {
    format!("{logical}/{array}/{i}")
}

/// The logical path of the dirt texture.
pub fn dirt_name(logical: &str) -> String {
    format!("{logical}/dirt")
}

/// The handles of an array's layers: one per entry, and the last again for
/// the layer [`array_layers`] pads.
fn layer_ids(logical: &str, array: &str, entries: usize) -> Vec<u32> {
    (0..array_layers(entries))
        .map(|i| trino_core::asset_id(&layer_name(logical, array, i.min(entries - 1))))
        .collect()
}

/// The `TPAL` blob of a palette whose textures are `textures`.
pub fn blob(logical: &str, def: &PaletteDef, textures: &Textures) -> Vec<u8> {
    let n = def.entries.len();
    let mut out = Vec::with_capacity(blob_len(n));
    out.extend_from_slice(&PALETTE_MAGIC);
    out.extend_from_slice(&[PALETTE_VERSION, n as u8, array_layers(n) as u8, 0]);
    out.extend_from_slice(&(textures.width as u16).to_le_bytes());
    out.extend_from_slice(&(textures.height as u16).to_le_bytes());
    for v in [
        def.span_m,
        def.blend,
        def.dirt_scale,
        def.vary.scale_m,
        def.vary.brightness,
        def.vary.hue,
    ] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    let dirt = textures
        .dirt
        .as_ref()
        .map_or(0, |_| trino_core::asset_id(&dirt_name(logical)));
    out.extend_from_slice(&dirt.to_le_bytes());
    let tints = def.default_tints();
    for t in tints.iter().take(MAX_TINTS) {
        out.extend_from_slice(&[t.r, t.g, t.b, t.a]);
    }
    debug_assert_eq!(out.len(), HEADER);
    for (e, color) in def.entries.iter().zip(&textures.color) {
        let start = out.len();
        out.extend_from_slice(&mean_color(color));
        out.push(e.tint.as_deref().map_or(0, |t| def.tint_group(t)));
        out.extend_from_slice(&e.uv_scale.to_le_bytes());
        out.extend_from_slice(&e.gloss.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        debug_assert_eq!(out.len() - start, ENTRY_BYTES);
    }
    for array in ["color", "maps"] {
        for id in layer_ids(logical, array, n) {
            out.extend_from_slice(&id.to_le_bytes());
        }
    }
    debug_assert_eq!(out.len(), blob_len(n));
    out
}

/// One texture to encode: a layer of an array, or the dirt.
pub struct Layer<'a> {
    pub logical: String,
    /// The maps array (always `BC7`).
    pub maps: bool,
    pub width: u32,
    pub height: u32,
    pub rgba: &'a [u8],
}

/// Every texture of a palette: the `color` layers, the `maps` layers, then
/// the dirt. A padded layer is not one: it names the last entry's.
pub fn layers<'a>(logical: &str, textures: &'a Textures) -> Vec<Layer<'a>> {
    let (width, height) = (textures.width, textures.height);
    let arrays = [("color", &textures.color), ("maps", &textures.maps)];
    let dirt = textures.dirt.as_ref().map(|(width, height, rgba)| Layer {
        logical: dirt_name(logical),
        maps: false,
        width: *width,
        height: *height,
        rgba,
    });
    arrays
        .into_iter()
        .flat_map(|(array, images)| {
            images.iter().enumerate().map(move |(i, rgba)| Layer {
                logical: layer_name(logical, array, i),
                maps: array == "maps",
                width,
                height,
                rgba,
            })
        })
        .chain(dirt)
        .collect()
}

/// A layer's file for `platform` (PC or Web) and the entry's format name.
pub fn encode_layer(
    platform: Platform,
    def: &PaletteDef,
    layer: &Layer<'_>,
) -> Result<(Vec<u8>, &'static str), String> {
    let (width, height) = (layer.width, layer.height);
    let small = !layer.maps && def.color_format == "BC1";
    let mip = if layer.maps {
        maps_mip()
    } else {
        MipAlpha::Opacity
    };
    if platform == Platform::Web {
        let mode = if small {
            Ktx2Mode::Etc1s
        } else {
            Ktx2Mode::Uastc
        };
        let e = ktx2::encode_mipmapped(mode, width, height, layer.rgba, mip)?;
        return Ok((e.ktx2, "KTX2"));
    }
    let format = if small { BcFormat::Bc1 } else { BcFormat::Bc7 };
    let blocks = format.encode_chain(width, height, layer.rgba, mip);
    let sprite = BlockSprite {
        width,
        height,
        format,
        traits: Traits {
            chain: Some(mip),
            alpha: trino_core::SpriteAlpha::of_rgba(layer.rgba),
        },
        blocks: &blocks,
    };
    Ok((sprite.write(), "TBCS"))
}

/// GPU bytes of a palette: the two arrays (every layer and mip level) and
/// the dirt.
pub fn texture_bytes(
    assets_root: &Path,
    manifest: &Manifest,
    platform: Platform,
    logical: &str,
) -> Result<u64, String> {
    let (def, _) = load_def(assets_root, manifest, logical)?;
    let (w, h, _) = master(assets_root, manifest, platform, &def.entries[0].color)
        .map_err(|e| format!("`{logical}`: {e}"))?;
    let color = if def.color_format == "BC1" {
        BcFormat::Bc1
    } else {
        BcFormat::Bc7
    };
    // The Web's ETC1S and UASTC transcode to the same sizes.
    let layers = array_layers(def.entries.len()) as u64;
    let dirt = match &def.dirt {
        Some(sprite) => {
            let (w, h, _) = master(assets_root, manifest, platform, sprite)
                .map_err(|e| format!("`{logical}`: dirt: {e}"))?;
            color.chain_bytes(w, h)
        }
        None => 0,
    };
    Ok(layers * (color.chain_bytes(w, h) + BcFormat::Bc7.chain_bytes(w, h)) + dirt)
}

/// What a model's bake needs of the palette it names.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteBake {
    /// Surfaces the palette has: a vertex naming another fails the bake.
    pub entries: u8,
    /// Read the glTF's second color set (`surf = "color1"`) when a
    /// primitive has no surface attribute.
    pub color1: bool,
    /// The consoles' colors. `None`: the bake writes `SURF`.
    pub console: Option<Box<ConsoleColors>>,
}

/// The colors a console's vertices take from a palette.
#[derive(Clone, Debug, PartialEq)]
pub struct ConsoleColors {
    /// Per surface: its mean color and its tint group (0..=4).
    pub entries: Vec<([u8; 3], u8)>,
    /// Per vertex dirt value, what multiplies the color (255: nothing).
    pub dirt: [[u8; 3]; 256],
}

impl ConsoleColors {
    /// The vertex color and color slot of a vertex of color `color` and
    /// surface values `[entry, dirt, occlusion, _]`.
    pub fn apply(&self, color: [u8; 4], surf: [u8; 4]) -> ([u8; 4], u8) {
        let (mean, tint) = self.entries[surf[0] as usize];
        let dirt = self.dirt[surf[1] as usize];
        let mul = |a: u8, b: u8| ((a as u32 * b as u32 + 127) / 255) as u8;
        let mut out = color;
        for c in 0..3 {
            out[c] = mul(mul(mul(color[c], mean[c]), dirt[c]), surf[2]);
        }
        (out, tint)
    }
}

/// For each vertex dirt value, the mean over the dirt texture of what the
/// PC multiplies by: the texel's color where its alpha lets it through.
fn dirt_factors(rgba: &[u8]) -> [[u8; 3]; 256] {
    // The texels by alpha: how many, and the sum of each color.
    let mut count = [0u64; 256];
    let mut sum = [[0u64; 3]; 256];
    for p in rgba.as_chunks::<4>().0 {
        let a = p[3] as usize;
        count[a] += 1;
        for c in 0..3 {
            sum[a][c] += p[c] as u64;
        }
    }
    let texels = (rgba.len() / 4).max(1) as f64;
    core::array::from_fn(|v| {
        let mut total = [0.0f64; 3];
        for a in 0..256 {
            if count[a] == 0 {
                continue;
            }
            // `clamp((dirt - (1 - alpha)) * 4, 0, 1)`, the shade's rule.
            let through = ((v as f64 + a as f64 - 255.0) / 255.0 * 4.0).clamp(0.0, 1.0);
            for c in 0..3 {
                let plain = count[a] as f64 * 255.0;
                total[c] += plain + (sum[a][c] as f64 - plain) * through;
            }
        }
        total.map(|t| (t / texels + 0.5) as u8)
    })
}

impl Manifest {
    /// What `decl`'s bake for `platform` needs of its palette; `None` for a
    /// model without one.
    pub fn palette_bake(
        &self,
        assets_root: &Path,
        platform: Platform,
        decl: &ModelDecl,
    ) -> Result<Option<PaletteBake>, String> {
        let Some(logical) = &decl.palette else {
            return Ok(None);
        };
        let (def, _) = load_def(assets_root, self, logical)?;
        let console = if matches!(platform, Platform::Pc | Platform::Web) {
            None
        } else {
            let mut entries = Vec::with_capacity(def.entries.len());
            for (i, e) in def.entries.iter().enumerate() {
                let (_, _, rgba) = master(assets_root, self, platform, &e.color)
                    .map_err(|m| format!("`{logical}`: entries[{i}] `{}` color: {m}", e.name))?;
                let tint = e.tint.as_deref().map_or(0, |t| def.tint_group(t));
                entries.push((mean_color(&rgba), tint));
            }
            let dirt = match &def.dirt {
                Some(sprite) => {
                    let (_, _, rgba) = master(assets_root, self, platform, sprite)
                        .map_err(|m| format!("`{logical}`: dirt: {m}"))?;
                    dirt_factors(&rgba)
                }
                None => [[255; 3]; 256],
            };
            Some(Box::new(ConsoleColors { entries, dirt }))
        };
        Ok(Some(PaletteBake {
            entries: def.entries.len() as u8,
            color1: decl.surf.is_some(),
            console,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dirt_factors_follow_the_alpha_rule() {
        // Two texels: black dirt that comes through first (alpha 255) and
        // black dirt that comes through last (alpha 64).
        let table = dirt_factors(&[0, 0, 0, 255, 0, 0, 0, 64]);
        assert_eq!(table[0], [255; 3], "no dirt");
        assert_eq!(table[64], [128; 3], "only the first texel shows");
        assert_eq!(table[255], [0; 3], "both show");
    }

    #[test]
    fn the_mean_is_taken_in_linear_light() {
        // Half black, half white is middle gray in light, 188 encoded.
        assert_eq!(mean_color(&[0, 0, 0, 255, 255, 255, 255, 255]), [188; 3]);
    }

    #[test]
    fn console_colors_multiply_and_give_the_tint_group() {
        let colors = ConsoleColors {
            entries: vec![([255, 128, 0], 2)],
            dirt: [[255; 3]; 256],
        };
        let (c, slot) = colors.apply([200, 200, 200, 90], [0, 0, 255, 0]);
        assert_eq!((c, slot), ([200, 100, 0, 90], 2));
        let (c, _) = colors.apply([200, 200, 200, 255], [0, 0, 0, 0]);
        assert_eq!(c, [0, 0, 0, 255], "fully occluded");
    }
}
