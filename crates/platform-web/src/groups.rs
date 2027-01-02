//! Asset groups on the Web (issue #56): the pack holds the `boot` group and
//! names the others ([`crate::pack::Kind::Group`]); each of those is a
//! bundle beside the pack ([`crate::pack::bundle_url`]).
//!
//! `Platform::load_group` starts the bundle's download (a level loaded again
//! takes it from the browser's HTTP cache: the page keeps no bundle past the
//! load, [`crate::bundles`]); [`pump`],
//! once per frame before the game's update, decodes its entries (LZ4,
//! `trino_core::bundle`) and uploads them for `Caps::load_budget_us`, the
//! progress counting the bundle's bytes. An asset two groups hold
//! loads once and goes with the last of them; what each takes is what its
//! backend holds (`PcRenderer::sprite_bytes`, `WebAudio::clip_bytes`, …),
//! counted in `Platform::memory`.

use std::collections::HashMap;

use trino_core::bundle::{EntryKind as K, MemoryCategory};
use trino_core::group::HeapMeter;
use trino_core::mem::HeapStats;
use trino_core::{
    FontId, GroupHolder, GroupId, LoadState, MemoryReport, ModelId, MusicId, Renderer, SoundId,
    SpriteId,
};
use trino_render_wgpu::PcRenderer;

use crate::assets::TextureTarget;
use crate::bundles::{Asset, Bundles, Step};
use crate::{WebAudio, WebPlatform};

/// The groups' state, kept by [`WebPlatform`].
pub(crate) struct Groups {
    pub(crate) bundles: Bundles,
    /// What each loaded or loading group holds, and every held asset's
    /// (references, bytes).
    held_by: HashMap<u32, Vec<(K, u32)>>,
    held: HashMap<(u8, u32), (u32, u32)>,
    /// Blobs of loaded non-boot groups (`Platform::group_blob`).
    pub(crate) blobs: HashMap<u32, Vec<u8>>,
    pub(crate) memory: MemoryReport,
    /// Groups ready since the GPU last said it had room (issue #287).
    pub(crate) fresh: Vec<GroupId>,
    /// The page's allocator, when the app counts it (`trino_core::mem::Counting`).
    pub(crate) heap: Option<&'static dyn HeapStats>,
    meter: HeapMeter,
}

impl Groups {
    pub(crate) fn new(ram_bytes: u32) -> Self {
        Groups {
            bundles: Bundles::default(),
            held_by: HashMap::new(),
            held: HashMap::new(),
            blobs: HashMap::new(),
            memory: MemoryReport {
                ram_bytes,
                ..MemoryReport::default()
            },
            fresh: Vec::new(),
            heap: None,
            meter: HeapMeter::default(),
        }
    }

    /// `Platform::load_group_for`: fetches the bundle when it must.
    pub(crate) fn load(&mut self, g: GroupId, by: GroupHolder) -> LoadState {
        self.bundles.load(g, by, send)
    }

    /// The GPU refused something since `g` went up, maybe an asset of it.
    pub(crate) fn reload(&mut self, g: GroupId) {
        self.bundles.reload(g, send);
    }

    /// The GPU had room for the first `n` groups that were not confirmed.
    pub(crate) fn confirm(&mut self, n: usize) {
        for g in self.fresh.drain(..n) {
            self.bundles.confirmed(g);
        }
    }

    /// The renderer's copy of the mesh `id` grew by `bytes` (or shrank).
    pub(crate) fn mesh_changed(&mut self, id: ModelId, bytes: i64) {
        // (One of the packs is not in `held`: it is never unloaded.)
        if let Some(h) = self.held.get_mut(&(K::Model as u8, id.0)) {
            h.1 = h.1.saturating_add_signed(bytes as i32);
        }
        let (n, meshes) = (bytes.unsigned_abs() as u32, MemoryCategory::Meshes);
        if bytes < 0 {
            self.memory.sub(meshes, n);
        } else {
            self.memory.add(meshes, n);
        }
    }

    /// The groups that hold any of `models`, and where their bundles are.
    pub(crate) fn sources(&self, models: &[ModelId]) -> Vec<(GroupId, String)> {
        let holds = |held: &[(K, u32)]| {
            (held.iter()).any(|&(k, id)| k == K::Model && models.contains(&ModelId(id)))
        };
        self.held_by
            .iter()
            .filter(|(_, held)| holds(held))
            .filter_map(|(&g, _)| Some((GroupId(g), self.bundles.url(GroupId(g))?)))
            .collect()
    }

    /// What `Platform::memory` reports: the heap (when counted), the
    /// resident assets, the groups.
    pub(crate) fn report(&self) -> MemoryReport {
        let (used, peak) = self.heap.map_or((0, 0), |h| (h.used(), h.peak()));
        MemoryReport {
            heap_used: used as u32,
            heap_peak: (peak as u32).max(self.meter.peak()),
            groups_resident: self.bundles.table.resident(),
            groups_loading: self.bundles.table.loading(),
            ..self.memory
        }
    }

    pub(crate) fn sample(&mut self) {
        if let Some(h) = self.heap {
            self.meter.sample(h.used() as u32);
        }
    }
}

/// Fetch a bundle.
fn send(r: crate::bundles::Request) {
    // (A browser without `AbortController` fetches to the end.)
    let controller = web_sys::AbortController::new().ok();
    let signal = controller.as_ref().map(web_sys::AbortController::signal);
    if let Some(c) = controller {
        *r.abort.borrow_mut() = Some(Box::new(move || c.abort()));
    }
    wasm_bindgen_futures::spawn_local(async move {
        let answer = crate::runtime::fetch_with(&r.url, r.cache, signal.as_ref()).await;
        *r.slot.borrow_mut() = Some(answer);
    });
}

/// The renderer's assets of `bundle`, `g`'s, uploaded again: the renderer is
/// a new one, on a context the browser gave back (issue #287). What the
/// audio and the game hold is still there.
pub(crate) fn put_back(
    renderer: &mut PcRenderer,
    g: GroupId,
    bundle: Vec<u8>,
    tier: trino_core::HwTier,
    target: TextureTarget,
) -> Result<(), String> {
    crate::bundles::assets(g, bundle, tier, |a| upload(renderer, &a, target))
}

/// The loader's frame (see the module docs): free what was unloaded, then
/// decode the downloaded groups for `Caps::load_budget_us`.
pub(crate) fn pump(
    renderer: &mut PcRenderer,
    audio: &mut WebAudio,
    platform: &mut WebPlatform,
    target: TextureTarget,
) {
    let tier = trino_core::Platform::hw_tier(platform);
    let now = || {
        web_sys::window()
            .and_then(|w| w.performance())
            .map_or(0.0, |p| p.now() * 1000.0)
    };
    let groups = &mut platform.groups;
    free(renderer, audio, groups);
    if groups.bundles.table.loading() == 0 {
        return;
    }
    let budget = renderer.caps().load_budget_us as f64;
    let start = now();
    while let Some(step) = groups.bundles.next(tier) {
        match step {
            Step::Asset {
                group,
                asset,
                done,
                total,
            } => {
                if let Err(e) = hold(group, asset, renderer, audio, groups, target) {
                    failed(group, &e);
                    groups.bundles.fail(group);
                    free(renderer, audio, groups);
                    continue;
                }
                groups.bundles.table.set_progress(group, done, total);
                groups.sample();
            }
            Step::Ready(g) => {
                groups.fresh.push(g);
                continue;
            }
            Step::Failed(group, why) => {
                failed(group, &why);
                free(renderer, audio, groups);
                continue;
            }
        }
        if now() - start >= budget {
            break;
        }
    }
}

fn failed(g: GroupId, why: &str) {
    crate::js::log(&format!("TRINO_ASSETS: group {:08x}: {why}", g.0));
}

/// Free what the groups unloaded, cancelled or failed since had loaded.
fn free(renderer: &mut PcRenderer, audio: &mut WebAudio, groups: &mut Groups) {
    while let Some(g) = groups.bundles.take_free() {
        release(g, renderer, audio, groups);
    }
}

/// `g` holds `asset`: uploaded now, or one more reference to what another
/// group uploaded.
fn hold(
    g: GroupId,
    asset: Asset,
    renderer: &mut PcRenderer,
    audio: &mut WebAudio,
    groups: &mut Groups,
    target: TextureTarget,
) -> Result<(), String> {
    let (kind, id) = (asset.kind, asset.id);
    groups.held_by.entry(g.0).or_default().push((kind, id));
    if let Some(h) = groups.held.get_mut(&(kind as u8, id)) {
        h.0 += 1;
        return Ok(());
    }
    let bytes = match kind {
        K::Sprite => {
            upload(renderer, &asset, target)?;
            renderer.sprite_bytes(SpriteId(id)) as u32
        }
        K::Sound => {
            audio.upload_sound_blob(SoundId(id), &asset.bytes)?;
            audio.clip_bytes(id, false) as u32
        }
        K::Music => {
            audio.upload_music_blob(MusicId(id), &asset.bytes)?;
            audio.clip_bytes(id, true) as u32
        }
        K::Model => {
            renderer.upload_mesh(ModelId(id), asset.bytes);
            renderer.mesh_bytes(ModelId(id)) as u32
        }
        K::Font => {
            renderer.upload_font(FontId(id), asset.bytes);
            renderer.font_bytes(FontId(id)) as u32
        }
        _ => {
            let n = asset.bytes.len() as u32;
            renderer.take_lut_blob(id, &asset.bytes);
            groups.blobs.insert(id, asset.bytes);
            n
        }
    };
    groups.memory.add(kind.category(), bytes);
    groups.held.insert((kind as u8, id), (1, bytes));
    Ok(())
}

/// `asset` into the renderer, when it is one of its.
fn upload(renderer: &mut PcRenderer, asset: &Asset, target: TextureTarget) -> Result<(), String> {
    let id = asset.id;
    match (asset.kind, &asset.ktx2) {
        (K::Sprite, Some(k)) => {
            crate::assets::upload_ktx2(renderer, SpriteId(id), k, target)?;
        }
        (K::Sprite, None) => crate::assets::upload_tspr(renderer, SpriteId(id), &asset.bytes)?,
        (K::Model, _) => renderer.upload_mesh(ModelId(id), asset.bytes.clone()),
        (K::Font, _) => renderer.upload_font(FontId(id), asset.bytes.clone()),
        (K::Blob, _) => {
            renderer.take_lut_blob(id, &asset.bytes);
        }
        _ => {}
    }
    Ok(())
}

/// Drop `g`'s references; free what no other group holds.
fn release(g: GroupId, renderer: &mut PcRenderer, audio: &mut WebAudio, groups: &mut Groups) {
    for (kind, id) in groups.held_by.remove(&g.0).unwrap_or_default() {
        let key = (kind as u8, id);
        let Some(h) = groups.held.get_mut(&key) else {
            continue;
        };
        h.0 -= 1;
        if h.0 > 0 {
            continue;
        }
        let bytes = groups.held.remove(&key).map_or(0, |h| h.1);
        groups.memory.sub(kind.category(), bytes);
        match kind {
            K::Sprite => {
                renderer.remove_sprite(SpriteId(id));
            }
            K::Sound => {
                audio.remove_sound(SoundId(id));
            }
            K::Music => {
                audio.remove_music(MusicId(id));
            }
            K::Model => {
                renderer.remove_mesh(ModelId(id));
            }
            K::Font => {
                renderer.remove_font(FontId(id));
            }
            _ => {
                renderer.remove_lut(trino_core::LutId(id));
                renderer.remove_mask(id);
                groups.blobs.remove(&id);
            }
        }
    }
}
