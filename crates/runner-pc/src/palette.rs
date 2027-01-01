//! The surface palettes of a bake, given to the renderer (issue #367, ADR
//! 0123): each one's `TPAL` table, its two texture arrays and its dirt, all
//! blobs the platform holds.

use trino_asset_pipeline::texture::bc::BlockSprite;
use trino_core::SpriteId;
use trino_core::palette::{PALETTE_MAGIC, PaletteId, SurfacePalette};
use trino_platform_pc::{CompressedFormat, PaletteArray, PcRenderer};

fn compressed(format: trino_asset_pipeline::BcFormat) -> CompressedFormat {
    match format {
        trino_asset_pipeline::BcFormat::Bc1 => CompressedFormat::Bc1,
        trino_asset_pipeline::BcFormat::Bc3 => CompressedFormat::Bc3,
        trino_asset_pipeline::BcFormat::Bc7 => CompressedFormat::Bc7,
    }
}

/// Upload the palettes among `blobs` (handles of blobs the platform holds):
/// a table that is one of them, and any palette already there that one of
/// them is a texture of.
pub fn upload_palettes<'a>(
    renderer: &mut PcRenderer,
    blob: impl Fn(u32) -> Option<&'a [u8]>,
    blobs: &[u32],
) {
    let is_table = |id: &u32| blob(*id).is_some_and(|b| b.starts_with(&PALETTE_MAGIC));
    let mut wanted: Vec<u32> = blobs.iter().copied().filter(is_table).collect();
    for id in renderer.palette_ids() {
        let touched = blob(id.0).is_some_and(|b| {
            SurfacePalette::parse(b).is_ok_and(|p| textures(&p).any(|t| blobs.contains(&t.0)))
        });
        if touched && !wanted.contains(&id.0) {
            wanted.push(id.0);
        }
    }
    for id in wanted {
        if let Err(e) = upload(renderer, &blob, PaletteId(id)) {
            eprintln!("TRINO_ASSET_ERROR: palette {id:#010x}: {e}");
        }
    }
}

/// Every texture a palette reads.
fn textures(p: &SurfacePalette<'_>) -> impl Iterator<Item = SpriteId> {
    let layers = (0..p.layers()).flat_map(|i| [p.color_layer(i), p.maps_layer(i)]);
    layers.chain([p.dirt()]).flatten()
}

fn block_sprite<'a>(
    blob: &impl Fn(u32) -> Option<&'a [u8]>,
    id: SpriteId,
) -> Result<BlockSprite<'a>, String> {
    let blob = blob(id.0).ok_or_else(|| format!("texture {:#010x} is not loaded", id.0))?;
    BlockSprite::parse(blob).ok_or_else(|| format!("texture {:#010x} is not a whole TBCS", id.0))
}

fn upload<'a>(
    renderer: &mut PcRenderer,
    blob: &impl Fn(u32) -> Option<&'a [u8]>,
    id: PaletteId,
) -> Result<(), String> {
    let bytes = blob(id.0).ok_or("its table is not loaded")?;
    let palette = SurfacePalette::parse(bytes).map_err(|e| e.to_string())?;
    renderer
        .upload_palette(id, bytes)
        .map_err(|e| e.to_string())?;
    for which in [PaletteArray::Color, PaletteArray::Maps] {
        let layers = (0..palette.layers())
            .map(|i| {
                let layer = match which {
                    PaletteArray::Color => palette.color_layer(i),
                    PaletteArray::Maps => palette.maps_layer(i),
                };
                block_sprite(blob, layer.ok_or("a layer has no texture")?)
            })
            .collect::<Result<Vec<_>, String>>()?;
        let format = layers.first().ok_or("no layers")?.format;
        let levels = layers
            .iter()
            .map(|s| {
                (s.format == format)
                    .then(|| format.levels(s.width, s.height, s.blocks))
                    .flatten()
                    .ok_or("its layers differ in format or size")
            })
            .collect::<Result<Vec<_>, _>>()?;
        let refs: Vec<&[&[u8]]> = levels.iter().map(Vec::as_slice).collect();
        if renderer.upload_palette_layers(id, which, Some(compressed(format)), &refs) {
            continue;
        }
        // No BC on this GPU (or TRINO_BC=0): the same pixels, decoded.
        let decoded = layers
            .iter()
            .zip(&levels)
            .map(|(s, levels)| {
                let level = |(l, blocks): (usize, &&[u8])| {
                    format.decode((s.width >> l).max(1), (s.height >> l).max(1), blocks)
                };
                levels
                    .iter()
                    .enumerate()
                    .map(level)
                    .collect::<Option<Vec<_>>>()
            })
            .collect::<Option<Vec<_>>>()
            .ok_or("a layer does not decode")?;
        let decoded: Vec<Vec<&[u8]>> = decoded
            .iter()
            .map(|l| l.iter().map(Vec::as_slice).collect())
            .collect();
        let refs: Vec<&[&[u8]]> = decoded.iter().map(Vec::as_slice).collect();
        if !renderer.upload_palette_layers(id, which, None, &refs) {
            return Err("its layers are not the size its table says".into());
        }
    }
    if let Some(dirt) = palette.dirt() {
        let s = block_sprite(blob, dirt)?;
        let levels = s
            .format
            .levels(s.width, s.height, s.blocks)
            .ok_or("the dirt is not whole")?;
        let (w, h) = (s.width, s.height);
        let format = compressed(s.format);
        let alpha = Some(s.traits.alpha);
        if !renderer.upload_sprite_compressed_levels(dirt, w, h, format, &levels, alpha) {
            let px = s
                .format
                .decode(w, h, levels[0])
                .ok_or("the dirt does not decode")?;
            renderer.upload_sprite(dirt, w, h, &px);
        }
    }
    Ok(())
}
