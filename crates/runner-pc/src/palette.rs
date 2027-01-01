//! The surface palettes of a bake, given to the renderer (issue #367, ADR
//! 0123): each one's `TPAL` table, its two texture arrays and its dirt, all
//! blobs the platform holds.

use trino_asset_pipeline::palette::{self, Array};
use trino_core::palette::PaletteId;
use trino_platform_pc::{CompressedFormat, PaletteArray, PcRenderer};

pub(crate) fn compressed(format: trino_asset_pipeline::BcFormat) -> CompressedFormat {
    match format {
        trino_asset_pipeline::BcFormat::Bc1 => CompressedFormat::Bc1,
        trino_asset_pipeline::BcFormat::Bc3 => CompressedFormat::Bc3,
        trino_asset_pipeline::BcFormat::Bc4 => CompressedFormat::Bc4,
        trino_asset_pipeline::BcFormat::Bc5 => CompressedFormat::Bc5,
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
    let loaded = renderer.palette_ids().into_iter().map(|p| p.0);
    for id in palette::tables_of(&blob, blobs, loaded) {
        if let Err(e) = upload(renderer, &blob, id) {
            eprintln!("TRINO_ASSET_ERROR: palette {id:#010x}: {e}");
        }
    }
}

fn upload<'a>(
    renderer: &mut PcRenderer,
    blob: &impl Fn(u32) -> Option<&'a [u8]>,
    id: u32,
) -> Result<(), String> {
    let baked = palette::baked(blob, id)?;
    let id = PaletteId(id);
    renderer
        .upload_palette(id, baked.table)
        .map_err(|e| format!("{e:?}"))?;
    upload_array(renderer, id, PaletteArray::Color, &baked.color)?;
    upload_array(renderer, id, PaletteArray::Maps, &baked.maps)?;
    let Some(d) = baked.dirt else {
        return Ok(());
    };
    let format = compressed(d.format);
    let (w, h, alpha) = (d.width, d.height, Some(d.alpha));
    if !renderer.upload_sprite_compressed_levels(d.id, w, h, format, &d.levels, alpha) {
        let pixels = d.format.decode(w, h, d.levels[0]);
        renderer.upload_sprite(d.id, w, h, &pixels.ok_or("the dirt does not decode")?);
    }
    Ok(())
}

fn upload_array(
    renderer: &mut PcRenderer,
    id: PaletteId,
    which: PaletteArray,
    array: &Array<'_>,
) -> Result<(), String> {
    let refs: Vec<&[&[u8]]> = array.layers.iter().map(Vec::as_slice).collect();
    if renderer.upload_palette_layers(id, which, Some(compressed(array.format)), &refs) {
        return Ok(());
    }
    // No BC on this GPU (or TRINO_BC=0): the same pixels, decoded.
    let decoded = array.decoded().ok_or("a layer does not decode")?;
    let decoded: Vec<Vec<&[u8]>> = decoded
        .iter()
        .map(|l| l.iter().map(Vec::as_slice).collect())
        .collect();
    let refs: Vec<&[&[u8]]> = decoded.iter().map(Vec::as_slice).collect();
    if !renderer.upload_palette_layers(id, which, None, &refs) {
        return Err("its layers are not the size its table says".into());
    }
    Ok(())
}
