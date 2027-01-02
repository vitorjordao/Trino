//! Painted instances (issue #372, ADR 0128): a mask over a shared mesh.
//!
//! The host uploads each `TPNM` blob once ([`PcRenderer::upload_mask`]) and
//! names it around a draw ([`Renderer::set_draw_mask`]). The mesh stays one;
//! the mask's four bytes per vertex are `SURF`'s.
//!
//! - A palette draw takes them for its surfaces: the CPU path in the corners
//!   it makes, the GPU path as a stream of its own in the mesh's place. The
//!   wet the mask adds darkens the vertex colors.
//! - Any other draw takes vertex colors: what the mask adds over the mesh's
//!   own surfaces browns and darkens them, and it goes the CPU T&L way
//!   (`PcGpuReject::Painted`).
//!
//! [`Renderer::set_draw_mask`]: trino_core::Renderer::set_draw_mask

use std::collections::HashMap;
use std::sync::Arc;

use trino_core::paint::{MaskBlob, PLAIN_SURF, added_color, own_section, wetted_color};
use trino_core::{Mesh, ModelId};

use super::PcRenderer;

type Bytes = Arc<[[u8; 4]]>;

/// What a mask gives a draw of one mesh.
#[derive(Clone, Default)]
pub(super) struct MaskDraw {
    /// The mask drawn.
    pub(super) id: u32,
    /// The vertex colors of a draw without a palette (`None`: the mesh's own,
    /// as paint of the palette entry alone leaves them).
    pub(super) colors: Option<Bytes>,
    /// For a draw with the palette, when the mask says something the mesh
    /// doesn't.
    pub(super) palette: Option<Painted>,
}

/// A painted instance's surfaces, for a palette draw.
#[derive(Clone)]
pub(super) struct Painted {
    pub(super) surf: Bytes,
    /// The mesh's colors darkened by the wet the mask adds (`None`: as they
    /// are).
    pub(super) colors: Option<Bytes>,
}

/// A mask's part over one mesh: the instance's model, or a level of detail's.
struct Mask {
    model: ModelId,
    surf: Bytes,
    /// What it draws, and the mesh's revision that was made from.
    made: Option<(u64, MaskDraw)>,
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
                surf: surf.into(),
                made: None,
            })
            .collect();
        self.masks.by_id.insert(id, meshes);
        if let Some(gpu) = &mut self.gpu {
            gpu.forget_paint(id);
        }
        // A shadow or a picture kept from before shows the old paint.
        self.mesh_rev += 1;
        true
    }

    pub fn remove_mask(&mut self, id: u32) {
        self.masks.by_id.remove(&id);
        if let Some(gpu) = &mut self.gpu {
            gpu.forget_paint(id);
        }
    }

    /// Bytes the masks take, beside the meshes they lie over.
    pub fn mask_bytes(&self) -> u64 {
        (self.masks.by_id.values().flatten())
            .map(|m| {
                let made = m.made.as_ref().map(|(_, d)| d);
                let wet = made.and_then(|d| d.palette.as_ref()?.colors.as_ref());
                let colors = [made.and_then(|d| d.colors.as_ref()), wet];
                let more: usize = colors.iter().flatten().map(|c| c.len()).sum();
                (m.surf.len() + more) as u64 * 4
            })
            .sum()
    }

    /// What the current mask gives the next draw of `model`, when it is over
    /// it. A mask of another length (the mesh changed since the bake) paints
    /// nothing. `Err`: the mesh's vertices were let go of; they are asked
    /// for, and the draw waits for them rather than show unpainted.
    pub(super) fn mask_draw(&mut self, model: ModelId) -> Result<Option<MaskDraw>, ()> {
        let Some(id) = self.masks.current else {
            return Ok(None);
        };
        let Some(meshes) = self.masks.by_id.get_mut(&id) else {
            return Ok(None);
        };
        let held = own_section(model);
        let held = (meshes.iter().find(|m| m.model == held)).map(|m| m.surf.clone());
        let Some(mask) = meshes.iter_mut().find(|m| m.model == model) else {
            return Ok(None);
        };
        let rev = self.mesh_revs.get(&model.0).copied().unwrap_or(0);
        if let Some((made, draw)) = &mask.made
            && *made == rev
        {
            return Ok(Some(draw.clone()));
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
        // (A console profile's twin of a palette model has no `SURF`: its
        // colors hold the model's own, which the blob brings.)
        let held = held.filter(|h| h.len() == mask.surf.len());
        let own = |i: usize| {
            let held = || held.as_ref().map_or(PLAIN_SURF, |h| h[i]);
            base.surf(i).unwrap_or_else(held)
        };
        // (A mask that recolors nothing leaves the draw where it was.)
        let recolored = |color: &dyn Fn(usize, [u8; 4], [u8; 4]) -> [u8; 4]| {
            let colors: Bytes = (base.colors().iter())
                .zip(mask.surf.iter())
                .enumerate()
                .map(|(i, (&c, &s))| color(i, c, s))
                .collect();
            (colors[..] != *base.colors()).then_some(colors)
        };
        let differs = base.has_surf() && (0..mask.surf.len()).any(|i| own(i) != mask.surf[i]);
        let draw = MaskDraw {
            id,
            colors: recolored(&|i, c, s| added_color(c, own(i), s)),
            palette: differs.then(|| Painted {
                surf: mask.surf.clone(),
                colors: recolored(&|i, c, s| wetted_color(c, own(i)[3], s[3])),
            }),
        };
        mask.made = Some((rev, draw.clone()));
        Ok(Some(draw))
    }
}
