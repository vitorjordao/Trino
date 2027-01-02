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
//! A layer is a blob to every loader, under `surfaces/<name>/color/<index>` or
//! `surfaces/<name>/maps/<index>`, by the surface's index (the dirt:
//! `surfaces/<name>/dirt`): a `TBCS`
//! file on the PC
//! (`crate::texture::bc::BlockSprite`), a KTX2 file on the Web. A palette
//! is in the `boot` group.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use trino_core::access::color::{to_linear, to_srgb};
use trino_core::mip::MipAlpha;
use trino_core::palette::{
    DIRT_PROJECT, ENTRY_BYTES, ENTRY_PROJECT, ENTRY_UNTILE, ENTRY_USED, HEADER, MAX_TINTS,
    PALETTE_MAGIC, PALETTE_VERSION, SurfacePalette, array_layers, blob_len,
};
use trino_core::{SpriteAlpha, SpriteId};
use trino_scene::palette::PaletteDef;

use crate::manifest::{Manifest, ModelDecl, Platform, SpriteDecl};
use crate::model::ModelOptions;
use crate::record::chain;
use crate::resolve::resolve_source;
use crate::texture::bc::{BcFormat, BlockSprite, Traits};
use crate::texture::{Ktx2Mode, TexKind, TextureReport, ktx2};

/// One texture array of a baked palette, as a PC host uploads it.
pub struct Array<'a> {
    pub format: BcFormat,
    pub width: u32,
    pub height: u32,
    /// Per layer, its mip levels as blocks.
    pub layers: Vec<Vec<&'a [u8]>>,
}

impl Array<'_> {
    /// The same pixels as RGBA8, for a GPU without BC.
    pub fn decoded(&self) -> Option<Vec<Vec<Vec<u8>>>> {
        let level = |(l, blocks): (usize, &&[u8])| {
            let (w, h) = ((self.width >> l).max(1), (self.height >> l).max(1));
            self.format.decode(w, h, blocks)
        };
        let layers = self.layers.iter();
        layers
            .map(|l| l.iter().enumerate().map(level).collect())
            .collect()
    }
}

/// A baked palette's dirt: a sprite of its own size.
pub struct Dirt<'a> {
    pub id: SpriteId,
    pub format: BcFormat,
    pub width: u32,
    pub height: u32,
    pub alpha: SpriteAlpha,
    pub levels: Vec<&'a [u8]>,
}

/// A baked PC palette: its `TPAL` table and what the table names.
pub struct Baked<'a> {
    pub table: &'a [u8],
    pub color: Array<'a>,
    pub maps: Array<'a>,
    pub dirt: Option<Dirt<'a>>,
}

/// Every texture a palette reads.
fn textures_of(p: &SurfacePalette<'_>) -> impl Iterator<Item = SpriteId> {
    let layers = (0..p.layers()).flat_map(|i| [p.color_layer(i), p.maps_layer(i)]);
    layers.chain([p.dirt()]).flatten()
}

/// The handles of the tables a host uploads after `blobs` arrived: those
/// among them that are tables, and any of `loaded` that one of them is a
/// texture of.
pub fn tables_of<'a>(
    blob: &impl Fn(u32) -> Option<&'a [u8]>,
    blobs: &[u32],
    loaded: impl IntoIterator<Item = u32>,
) -> Vec<u32> {
    let is_table = |id: &u32| blob(*id).is_some_and(|b| b.starts_with(&PALETTE_MAGIC));
    let mut out: Vec<u32> = blobs.iter().copied().filter(is_table).collect();
    for id in loaded {
        let touched = blob(id).is_some_and(|b| {
            SurfacePalette::parse(b).is_ok_and(|p| textures_of(&p).any(|t| blobs.contains(&t.0)))
        });
        if touched && !out.contains(&id) {
            out.push(id);
        }
    }
    out
}

/// The palette whose table is the blob `id`, with its textures.
pub fn baked<'a>(blob: &impl Fn(u32) -> Option<&'a [u8]>, id: u32) -> Result<Baked<'a>, String> {
    let table = blob(id).ok_or("its table is not loaded")?;
    let palette = SurfacePalette::parse(table).map_err(|e| format!("{e:?}"))?;
    let sprite = |id: SpriteId| {
        let b = blob(id.0).ok_or_else(|| format!("texture {:#010x} is not loaded", id.0))?;
        BlockSprite::parse(b).ok_or_else(|| format!("texture {:#010x} is not a whole TBCS", id.0))
    };
    let array = |maps: bool| -> Result<Array<'a>, String> {
        let layers = (0..palette.layers())
            .map(|i| {
                let layer = if maps {
                    palette.maps_layer(i)
                } else {
                    palette.color_layer(i)
                };
                sprite(layer.ok_or("a layer has no texture")?)
            })
            .collect::<Result<Vec<_>, String>>()?;
        let first = layers.first().ok_or("no layers")?;
        let (format, width, height) = (first.format, first.width, first.height);
        let layers = layers
            .iter()
            .map(|s| {
                ((s.format, s.width, s.height) == (format, width, height))
                    .then(|| format.levels(width, height, s.blocks))
                    .flatten()
                    .ok_or("its layers differ in format or size")
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Array {
            format,
            width,
            height,
            layers,
        })
    };
    let dirt = match palette.dirt() {
        None => None,
        Some(id) => {
            let s = sprite(id)?;
            let levels = s.format.levels(s.width, s.height, s.blocks);
            Some(Dirt {
                id,
                format: s.format,
                width: s.width,
                height: s.height,
                alpha: s.traits.alpha,
                levels: levels.ok_or("the dirt is not whole")?,
            })
        }
    };
    Ok(Baked {
        table,
        color: array(false)?,
        maps: array(true)?,
        dirt,
    })
}

/// The largest side of a palette's layers.
const MAX_SIDE: u32 = 4096;

/// A surface's maps where its texture has none: a flat normal, matte, level.
const FLAT: [u8; 4] = [128, 128, 255, 128];

/// What the mips of the maps average. The maps are numbers, not colors, and
/// their alpha is a height, so no channel weighs another.
fn maps_mip() -> MipAlpha {
    MipAlpha::Linear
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

fn sprite_decl<'a>(manifest: &'a Manifest, sprite: &str) -> Result<&'a SpriteDecl, String> {
    sprite
        .strip_prefix("sprites/")
        .and_then(|n| manifest.sprites.get(n))
        .ok_or_else(|| format!("`{sprite}` is not a sprite of the manifest"))
}

/// A sprite's master as `platform` reads it: width, height, RGBA8.
fn master(
    assets_root: &Path,
    manifest: &Manifest,
    platform: Platform,
    sprite: &str,
) -> Result<(u32, u32, Vec<u8>), String> {
    let decl = sprite_decl(manifest, sprite)?;
    // Through the sprite's own decode: `flip_green` turns a DirectX normal.
    decl.decode(&resolve_source(assets_root, platform, &decl.file)?)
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
            &sprite_decl(manifest, sprite).ok()?.file,
        )?);
    }
    Some(out)
}

/// What the palette `logical` is to the products' key: the settings of its
/// sprites, and every file it reads for `platform`, relative to `assets/`.
/// The PC and the Web pick surfaces and fold no colors: the definition does.
pub(crate) fn key_inputs(
    assets_root: &Path,
    manifest: &Manifest,
    platform: Platform,
    logical: &str,
) -> Option<(String, Vec<String>)> {
    let (def, file) = load_def(assets_root, manifest, logical).ok()?;
    if matches!(platform, Platform::Pc | Platform::Web) {
        return Some((String::new(), vec![file]));
    }
    let said = (def.entry_sprites().chain(def.dirt.as_deref()))
        .map(|s| format!("{:?}", sprite_decl(manifest, s).ok()))
        .collect();
    Some((said, inputs(assets_root, manifest, platform, logical)?))
}

/// The declared file of every sprite the palette names: part of what the
/// bake's record must see change.
pub(crate) fn sprite_files(assets_root: &Path, manifest: &Manifest, logical: &str) -> Vec<String> {
    let Ok((def, _)) = load_def(assets_root, manifest, logical) else {
        return Vec::new();
    };
    def.entry_sprites()
        .chain(def.dirt.as_deref())
        .filter_map(|s| sprite_decl(manifest, s).ok().map(|d| d.file.clone()))
        .collect()
}

/// A palette's textures, read and checked: one RGBA8 image per entry in
/// each array, all of one size.
pub struct Textures {
    pub width: u32,
    pub height: u32,
    /// Each surface's index, ascending: the order of the two arrays.
    pub indices: Vec<u8>,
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
        indices: Vec::new(),
        color: Vec::new(),
        maps: Vec::new(),
        dirt: None,
    };
    for (layer, e) in def.by_index().into_iter().enumerate() {
        let what = |field: &str| format!("`{logical}`: entry `{}` {field}", e.name);
        let (w, h, mut color) = read(&e.color, &what("color"))?;
        out.indices.push(e.index);
        if layer == 0 {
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

/// The logical path of the layer of surface `index` in an array (`color` or
/// `maps`).
pub fn layer_name(logical: &str, array: &str, index: u8) -> String {
    format!("{logical}/{array}/{index}")
}

/// The logical path of the dirt texture.
pub fn dirt_name(logical: &str) -> String {
    format!("{logical}/dirt")
}

/// The handles of an array's layers: one per surface in index order, and the
/// last again for the layer [`array_layers`] pads.
fn layer_ids(logical: &str, array: &str, indices: &[u8]) -> Vec<u32> {
    (0..array_layers(indices.len()))
        .map(|i| {
            let index = indices[i.min(indices.len() - 1)];
            trino_core::asset_id(&layer_name(logical, array, index))
        })
        .collect()
}

/// The `TPAL` blob of a palette whose textures are `textures`.
pub fn blob(logical: &str, def: &PaletteDef, textures: &Textures) -> Vec<u8> {
    let entries = def.by_index();
    let (slots, n) = (def.slots(), entries.len());
    let mut out = Vec::with_capacity(blob_len(slots, n));
    out.extend_from_slice(&PALETTE_MAGIC);
    let flags = if def.dirt_project { DIRT_PROJECT } else { 0 };
    out.extend_from_slice(&[PALETTE_VERSION, slots as u8, array_layers(n) as u8, flags]);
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
    let mut surfaces = entries.iter().zip(&textures.color).enumerate().peekable();
    for index in 0..slots {
        let start = out.len();
        match surfaces.next_if(|(_, (e, _))| e.index as usize == index) {
            Some((layer, (e, color))) => {
                out.extend_from_slice(&mean_color(color));
                out.push(e.tint.as_deref().map_or(0, |t| def.tint_group(t)));
                out.extend_from_slice(&e.uv_scale.to_le_bytes());
                out.extend_from_slice(&e.gloss.to_le_bytes());
                let mut flags = ENTRY_USED;
                if e.untile {
                    flags |= ENTRY_UNTILE;
                }
                if e.project {
                    flags |= ENTRY_PROJECT;
                }
                out.extend_from_slice(&[flags, layer as u8, 0, 0]);
            }
            None => out.resize(start + ENTRY_BYTES, 0),
        }
        debug_assert_eq!(out.len() - start, ENTRY_BYTES);
    }
    for array in ["color", "maps"] {
        for id in layer_ids(logical, array, &textures.indices) {
            out.extend_from_slice(&id.to_le_bytes());
        }
    }
    debug_assert_eq!(out.len(), blob_len(slots, n));
    out
}

/// One texture to encode: a layer of an array, or the dirt.
pub struct Layer<'a> {
    pub logical: String,
    /// The maps array: its mips average numbers.
    pub maps: bool,
    /// May be stored as `BC1`: the color array only. The maps are numbers and
    /// the dirt's alpha is a threshold ramp.
    pub bc1: bool,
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
        bc1: false,
        width: *width,
        height: *height,
        rgba,
    });
    arrays
        .into_iter()
        .flat_map(|(array, images)| {
            images.iter().enumerate().map(move |(i, rgba)| Layer {
                logical: layer_name(logical, array, textures.indices[i]),
                maps: array == "maps",
                bc1: array == "color",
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
    let small = layer.bc1 && def.color_format == "BC1";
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

/// One blob of a baked palette: its logical name, bytes and the format the
/// index gives it.
pub struct Blob {
    pub logical: String,
    pub bytes: Vec<u8>,
    pub format: &'static str,
}

/// What the palette `logical` (`def`) is on `platform` (PC or Web): its
/// layers, the dirt and, last, its table.
pub fn bake_blobs(
    assets_root: &Path,
    manifest: &Manifest,
    (platform, threads): (Platform, u32),
    logical: &str,
    def: &PaletteDef,
) -> Result<Vec<Blob>, String> {
    let textures = textures(assets_root, manifest, platform, logical, def)?;
    let layers = layers(logical, &textures);
    let encoded =
        crate::par::map_ordered(threads, &layers, |layer| encode_layer(platform, def, layer));
    let mut blobs = Vec::with_capacity(layers.len() + 1);
    for (layer, encoded) in layers.iter().zip(encoded) {
        let (bytes, format) = encoded.map_err(|e| format!("`{}`: {e}", layer.logical))?;
        blobs.push(Blob {
            logical: layer.logical.clone(),
            bytes,
            format,
        });
    }
    blobs.push(Blob {
        logical: logical.to_string(),
        bytes: blob(logical, def, &textures),
        format: "TPAL",
    });
    Ok(blobs)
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
    let (w, h, _) = master(assets_root, manifest, platform, &def.by_index()[0].color)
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
            BcFormat::Bc7.chain_bytes(w, h)
        }
        None => 0,
    };
    Ok(layers * (color.chain_bytes(w, h) + BcFormat::Bc7.chain_bytes(w, h)) + dirt)
}

/// `texture report`'s line of the palette `logical` on `platform` (the PC or
/// the Web): [`texture_bytes`] in memory. The Web's `bytes` is the download,
/// the KTX2 files the bake writes, so the layers are encoded to know it.
pub fn report(
    assets_root: &Path,
    manifest: &Manifest,
    platform: Platform,
    logical: &str,
) -> Result<TextureReport, String> {
    let (def, _) = load_def(assets_root, manifest, logical)?;
    // The bake's checks: one size for every layer, a dirt of a legal one.
    let textures = textures(assets_root, manifest, platform, logical, &def)?;
    let memory_bytes = texture_bytes(assets_root, manifest, platform, logical)?;
    let (width, height) = (textures.width, textures.height);
    let rgba8 = |w, h| trino_core::mip::rgba8_chain_bytes(w, h) as u64;
    let dirt = textures.dirt.as_ref().map_or(0, |d| rgba8(d.0, d.1));
    let rgba8 = 2 * array_layers(textures.indices.len()) as u64 * rgba8(width, height) + dirt;
    let (bytes, budget) = match platform {
        Platform::Web => {
            let mut download = 0;
            for layer in layers(logical, &textures) {
                download += encode_layer(platform, &def, &layer)?.0.len() as u64;
            }
            let budget = trino_core::Caps::WEB.texture_memory_bytes as u64;
            (download, Some(budget))
        }
        _ => (memory_bytes, None),
    };
    let dirt = match &textures.dirt {
        Some(_) => " and the dirt",
        None => "",
    };
    Ok(TextureReport {
        platform,
        format: match (platform, def.color_format.as_str()) {
            (Platform::Web, "BC1") => Ktx2Mode::Etc1s.name().into(),
            (Platform::Web, _) => Ktx2Mode::Uastc.name().into(),
            (_, format) => format.into(),
        },
        width,
        height,
        bytes,
        levels: trino_core::mip::levels(width, height),
        psnr: None,
        memory: "VRAM",
        memory_bytes,
        memory_budget: budget,
        note: Some(format!(
            "a surface palette: {} surfaces in a color and a maps array of {} layers{dirt}; \
             PSNR not measured",
            textures.indices.len(),
            array_layers(textures.indices.len()),
        )),
        auto: false,
        reason: "the palette file's `color_format`, maps and dirt BC7".into(),
        threshold: None,
        kind: TexKind::Color,
        angle: None,
        max_angle: None,
        normal: None,
        content: "surface palette",
        candidates: Vec::new(),
        rgba8: Some(rgba8),
    })
}

/// What a model's bake needs of the palette it names.
#[derive(Clone, Debug, PartialEq)]
pub struct PaletteBake {
    /// `surfaces/<name>`: the id `SURF` carries.
    pub logical: String,
    /// The surfaces, by index: a vertex naming another fails the bake.
    pub surfaces: Vec<(u8, String)>,
    /// Read the glTF's second color set (`surf = "color1"`) when a
    /// primitive has no surface attribute.
    pub color1: bool,
    /// The consoles' colors. `None`: the bake writes `SURF`.
    pub console: Option<Box<ConsoleColors>>,
}

impl PaletteBake {
    pub fn has(&self, index: u8) -> bool {
        self.surfaces.iter().any(|s| s.0 == index)
    }
}

/// The colors a console's vertices take from a palette.
#[derive(Clone, Debug, PartialEq)]
pub struct ConsoleColors {
    /// By surface index: its mean color and its tint group (0..=4). An index
    /// without a surface is never looked up.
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

/// For each vertex dirt value, the mean over the dirt texture of what the PC
/// multiplies by: the texel's color where its alpha lets it through. Averaged
/// in linear light, as the mean colors are, and encoded back.
fn dirt_factors(rgba: &[u8]) -> [[u8; 3]; 256] {
    // The texels by alpha: how many, and the sum of each linear color.
    let mut count = [0u64; 256];
    let mut sum = [[0.0f64; 3]; 256];
    for p in rgba.as_chunks::<4>().0 {
        let a = p[3] as usize;
        count[a] += 1;
        for c in 0..3 {
            sum[a][c] += to_linear(p[c]) as f64;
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
                let plain = count[a] as f64;
                total[c] += plain + (sum[a][c] - plain) * through;
            }
        }
        total.map(|t| to_srgb((t / texels) as f32))
    })
}

fn opaque(rgba: &[u8]) -> bool {
    rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255)
}

/// What bakes but is probably not meant: a `maps` texture without alpha has
/// no height, and a dirt without alpha no pattern (`model inspect` says so).
pub fn warnings(
    assets_root: &Path,
    manifest: &Manifest,
    logical: &str,
) -> Result<Vec<String>, String> {
    let (def, _) = load_def(assets_root, manifest, logical)?;
    let read = |sprite: &str| master(assets_root, manifest, Platform::Pc, sprite);
    let mut out = Vec::new();
    for e in def.by_index() {
        if let Some(maps) = &e.maps
            && opaque(&read(maps)?.2)
        {
            out.push(format!(
                "`{logical}`: entry `{}` maps `{maps}` has no alpha: its height is the highest \
                 everywhere, and it wins every blend",
                e.name
            ));
        }
    }
    if let Some(dirt) = &def.dirt
        && opaque(&read(dirt)?.2)
    {
        out.push(format!(
            "`{logical}`: dirt `{dirt}` has no alpha: its alpha is the pattern the dirt comes \
             through by"
        ));
    }
    Ok(out)
}

/// The palettes one bake has read for its models: each is decoded once per
/// platform, however many models name it.
#[derive(Default)]
pub struct PaletteMemo(Mutex<BTreeMap<(u8, String), PaletteBake>>);

impl Manifest {
    /// What `decl`'s bake for `platform` needs of its palette; `None` for a
    /// model without one.
    pub fn palette_bake(
        &self,
        assets_root: &Path,
        platform: Platform,
        decl: &ModelDecl,
        memo: &PaletteMemo,
    ) -> Result<Option<PaletteBake>, String> {
        let Some(logical) = &decl.palette else {
            return Ok(None);
        };
        // Held while reading, so models baked side by side wait for one read.
        let mut known = memo.0.lock().unwrap_or_else(|e| e.into_inner());
        let key = (platform as u8, logical.clone());
        let mut bake = match known.get(&key) {
            Some(b) => b.clone(),
            None => {
                let b = self.read_palette(assets_root, platform, logical)?;
                known.insert(key, b.clone());
                b
            }
        };
        bake.color1 = decl.surf.is_some();
        Ok(Some(bake))
    }

    /// Model `name`'s options for `platform`, its palette included: what
    /// every bake of a model outside the bake itself passes. The console
    /// grading stays the caller's ([`Manifest::console_grading`]).
    pub fn model_options(
        &self,
        assets_root: &Path,
        platform: Platform,
        name: &str,
        decl: &ModelDecl,
        memo: &PaletteMemo,
    ) -> Result<ModelOptions, String> {
        let mut opts = decl.options_for(platform, name);
        opts.palette = self
            .palette_bake(assets_root, platform, decl, memo)
            .map_err(|e| format!("`models/{name}`: {e}"))?;
        Ok(opts)
    }

    fn read_palette(
        &self,
        assets_root: &Path,
        platform: Platform,
        logical: &str,
    ) -> Result<PaletteBake, String> {
        let (def, _) = load_def(assets_root, self, logical)?;
        let console = if matches!(platform, Platform::Pc | Platform::Web) {
            None
        } else {
            let mut entries = vec![([255; 3], 0); def.slots()];
            for e in def.by_index() {
                let (_, _, rgba) = master(assets_root, self, platform, &e.color)
                    .map_err(|m| format!("`{logical}`: entry `{}` color: {m}", e.name))?;
                let tint = e.tint.as_deref().map_or(0, |t| def.tint_group(t));
                entries[e.index as usize] = (mean_color(&rgba), tint);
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
        Ok(PaletteBake {
            logical: logical.to_string(),
            surfaces: def
                .by_index()
                .iter()
                .map(|e| (e.index, e.name.clone()))
                .collect(),
            color1: false,
            console,
        })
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
        // Half the light: 188 encoded, not the 128 of the encoded mean.
        assert_eq!(table[64], [188; 3], "only the first texel shows");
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
