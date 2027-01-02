//! The surface palettes of a pack (issue #367, ADR 0123): each one's `TPAL`
//! table, and its textures, KTX2 files among the pack's blobs.

use std::collections::HashMap;

use trino_core::SpriteId;
use trino_core::palette::{PALETTE_MAGIC, PaletteId, SurfacePalette};
use trino_render_wgpu::{PaletteArray, PcRenderer};

use crate::assets::{TextureTarget, Transcoded, transcode_ktx2};
use crate::pack::{Entry, Kind};

/// The pack's blobs by handle.
pub(crate) fn blobs<'a>(entries: &[Entry<'a>]) -> HashMap<u32, &'a [u8]> {
    let blobs = entries.iter().filter(|e| e.kind == Kind::Blob);
    blobs.map(|e| (e.id, e.bytes)).collect()
}

/// Upload every palette among `blobs`.
pub(crate) fn upload(
    renderer: &mut PcRenderer,
    blobs: &HashMap<u32, &[u8]>,
    target: TextureTarget,
) -> Result<(), String> {
    for (&id, table) in blobs.iter().filter(|(_, b)| b.starts_with(&PALETTE_MAGIC)) {
        one(renderer, blobs, PaletteId(id), table, target)
            .map_err(|e| format!("palette {id:08x}: {e}"))?;
    }
    Ok(())
}

fn one(
    renderer: &mut PcRenderer,
    blobs: &HashMap<u32, &[u8]>,
    id: PaletteId,
    table: &[u8],
    target: TextureTarget,
) -> Result<(), String> {
    let palette = SurfacePalette::parse(table).map_err(|e| format!("{e:?}"))?;
    renderer
        .upload_palette(id, table)
        .map_err(|e| format!("{e:?}"))?;
    let texture = |renderer: &mut PcRenderer, id: Option<SpriteId>, target| {
        let id = id.ok_or("a layer has no texture")?;
        let bytes = blobs
            .get(&id.0)
            .ok_or_else(|| format!("texture {:08x} is not in the pack", id.0))?;
        transcode_ktx2(renderer, id, bytes, target).map(|t| (id, t))
    };
    for which in [PaletteArray::Color, PaletteArray::Maps] {
        let ids: Vec<_> = (0..palette.layers())
            .map(|i| match which {
                PaletteArray::Color => palette.color_layer(i),
                PaletteArray::Maps => palette.maps_layer(i),
            })
            .collect();
        let send = |renderer: &mut PcRenderer, target| -> Result<bool, String> {
            let layers = ids
                .iter()
                .map(|&i| texture(renderer, i, target).map(|(_, t)| t))
                .collect::<Result<Vec<Transcoded>, String>>()?;
            let format = layers.first().ok_or("no layers")?.format;
            let levels: Vec<Vec<&[u8]>> = layers
                .iter()
                .map(|t| t.levels.iter().map(|l| &l[..]).collect())
                .collect();
            let refs: Vec<&[&[u8]]> = levels.iter().map(Vec::as_slice).collect();
            Ok(renderer.upload_palette_layers(id, which, format, &refs))
        };
        // The device refused the format: the same layers decoded.
        if !send(renderer, target)? && !send(renderer, TextureTarget::Rgba8)? {
            return Err("its layers are not the size its table says".into());
        }
    }
    if let Some(dirt) = palette.dirt() {
        let bytes = blobs
            .get(&dirt.0)
            .ok_or("its dirt texture is not in the pack")?;
        crate::assets::upload_ktx2(renderer, dirt, bytes, target)?;
    }
    Ok(())
}
