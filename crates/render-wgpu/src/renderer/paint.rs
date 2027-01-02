//! Painted instances (issue #372, ADR 0128): a mask over a shared mesh.
//!
//! The host uploads each `TPNM` blob once ([`PcRenderer::upload_mask`]) and
//! names it around a draw ([`Renderer::set_draw_mask`]). The draw takes the
//! mask's vertex colors in place of the mesh's; the mesh stays one. A painted
//! draw goes the CPU T&L way (`PcGpuReject::Painted`): a GPU mask stream
//! comes with the palette's shader.
//!
//! [`Renderer::set_draw_mask`]: trino_core::Renderer::set_draw_mask

use std::collections::HashMap;
use std::sync::Arc;

use trino_core::paint::{MaskBlob, painted_color};
use trino_core::{Mesh, ModelId};

use super::PcRenderer;

/// A mask's vertex colors (`None`: the mesh's own), of one mesh revision.
type MaskColors = (u64, Option<Arc<[[u8; 4]]>>);

/// A mask's part over one mesh: the instance's model, or a level of detail's.
struct Mask {
    model: ModelId,
    surf: Vec<[u8; 4]>,
    /// The colors it gives (`None`: the mesh's own, as paint of the palette
    /// entry alone does), and the mesh's revision they were made from.
    colors: Option<MaskColors>,
}

#[derive(Default)]
pub(super) struct Masks {
    by_id: HashMap<u32, Vec<Mask>>,
    pub(super) current: Option<u32>,
}

impl PcRenderer {
    /// Keep the `TPNM` blob `id` for [`set_draw_mask`] to name; the same id
    /// again replaces it. `false`: the bytes are no mask.
    ///
    /// [`set_draw_mask`]: trino_core::Renderer::set_draw_mask
    pub fn upload_mask(&mut self, id: u32, blob: &[u8]) -> bool {
        let Some(mask) = MaskBlob::parse(blob) else {
            return false;
        };
        let meshes = (mask.meshes())
            .map(|(model, surf)| Mask {
                model,
                surf: surf.to_vec(),
                colors: None,
            })
            .collect();
        self.masks.by_id.insert(id, meshes);
        // A shadow or a picture kept from before shows the old paint.
        self.mesh_rev += 1;
        true
    }

    pub fn remove_mask(&mut self, id: u32) {
        self.masks.by_id.remove(&id);
    }

    /// Bytes the masks take, beside the meshes they lie over.
    pub fn mask_bytes(&self) -> u64 {
        (self.masks.by_id.values().flatten())
            .map(|m| {
                let colors = m.colors.as_ref().and_then(|(_, c)| c.as_deref());
                (m.surf.len() + colors.map_or(0, <[_]>::len)) as u64 * 4
            })
            .sum()
    }

    /// The colors the next draw of `model` takes, when the current mask is
    /// over it. A mask of another length (the mesh changed since the bake)
    /// paints nothing. `Err`: the mesh's vertices were let go of; they are
    /// asked for, and the draw waits for them rather than show unpainted.
    pub(super) fn mask_colors(&mut self, model: ModelId) -> Result<Option<Arc<[[u8; 4]]>>, ()> {
        let Some(meshes) = (self.masks.current).and_then(|id| self.masks.by_id.get_mut(&id)) else {
            return Ok(None);
        };
        let Some(mask) = meshes.iter_mut().find(|m| m.model == model) else {
            return Ok(None);
        };
        let rev = self.mesh_revs.get(&model.0).copied().unwrap_or(0);
        if let Some((made, colors)) = &mask.colors
            && *made == rev
        {
            return Ok(colors.clone());
        }
        let Some((tmdl, layout)) = self.meshes.get(&model.0) else {
            return Ok(None);
        };
        if !self.memory.kept.read(model.0) {
            return Err(());
        }
        let base = Mesh::from_layout(tmdl, layout);
        if base.colors().len() != mask.surf.len() {
            return Ok(None);
        }
        let colors: Arc<[[u8; 4]]> = (base.colors().iter())
            .zip(&mask.surf)
            .map(|(&c, &s)| painted_color(c, s))
            .collect();
        // A mask that recolors nothing leaves the draw where it was.
        let colors = (colors[..] != *base.colors()).then_some(colors);
        mask.colors = Some((rev, colors.clone()));
        Ok(colors)
    }
}
