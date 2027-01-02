//! The surface palettes of the editor's bake, given to a view's renderer
//! (issue #367). Decoded, as the editor uploads its other textures. The
//! editor does not link `trino-runner-pc`'s upload: that crate's counting
//! allocator would clash with the one the editor's tests install.

use trino_asset_pipeline::palette::{self, Array};
use trino_core::palette::PaletteId;
use trino_platform_pc::{PaletteArray, PcRenderer};

/// Upload the palettes among `blobs`: a table that is one of them, and any
/// palette already there that one of them is a texture of.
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
    if let Some(d) = baked.dirt {
        let pixels = d.format.decode(d.width, d.height, d.levels[0]);
        let pixels = pixels.ok_or("the dirt does not decode")?;
        renderer.upload_sprite(d.id, d.width, d.height, &pixels);
    }
    Ok(())
}

fn upload_array(
    renderer: &mut PcRenderer,
    id: PaletteId,
    which: PaletteArray,
    array: &Array<'_>,
) -> Result<(), String> {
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
