//! The renderer's video memory (issue #287, ADR 0091): what it holds, how it
//! starts over with less, and what a page is told when the GPU refuses.
//!
//! The defaults ([`MemoryPolicy::KEEP`]) are the PC's, as always. The Web's
//! host runs [`MemoryPolicy::SAVE`].

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use trino_core::{Mesh, ModelId};

use super::{PcFrameTimes, PcRenderer, create_targets};

/// What the renderer does to hold less video memory. Pictures are the same
/// under either.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryPolicy {
    /// A new size lets go of the old targets *before* it makes the new ones:
    /// for a moment there is no picture instead of two. Whoever holds
    /// [`PcRenderer::offscreen_view`] must take it again before it draws.
    pub release_first: bool,
    /// When a mesh goes up to the GPU T&L.
    pub meshes: MeshUpload,
    /// Frames without water after which its copies of the depth are let go of:
    /// the next water makes them again, and no picture tells. `None`: kept
    /// until they are asked for in another size.
    pub idle_frames: Option<u32>,
    /// Frames after which a render target of the game
    /// ([`Renderer::begin_target`](trino_core::Renderer::begin_target)) that was
    /// neither drawn nor shown is let go of. One shown again without being
    /// drawn first then shows nothing, so this is for a game that draws its
    /// targets whenever it shows them. `None`, in both policies: a target keeps
    /// its picture until it is drawn again, as `trino_core::target` says.
    pub idle_targets: Option<u32>,
    /// Let go of the vertices of a mesh the GPU T&L holds once nothing on the
    /// CPU read them for so many of the renderer's frames (a mapped or planar
    /// shadow, a draw the GPU path refuses, `inspect_model`). A late reader
    /// goes without them (no shadow, no draw, `false`) until the host gives
    /// them back ([`PcRenderer::take_wanted_meshes`]), and they stay from then
    /// on. `None`: always kept.
    pub release_meshes: Option<u32>,
    /// The most bytes the triangles of still casters may take on the GPU for
    /// the sun's shadow map, once for all of them (ADR 0025 §14). A caster
    /// past it is sent again every frame, as one that moves is; so is every one
    /// once the GPU refused something ([`PcRenderer::forget_gpu_meshes`]).
    pub shadow_casters: u64,
    /// The most bytes, on the GPU and beside it, of the meshes a game has kept
    /// ([`DynamicMesh::kept`](trino_core::DynamicMesh::kept)). What doesn't fit
    /// is sent with each draw, as a mesh that isn't kept: no picture tells.
    pub kept_meshes: u64,
}

/// When the GPU T&L gets a mesh's vertices.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeshUpload {
    /// As it is loaded: no draw waits for it, seen or not.
    AtLoad,
    /// With its first draw inside the view (or
    /// [`Renderer::preload_model`](trino_core::Renderer::preload_model)): a
    /// level's unseen half takes no video memory.
    FirstDraw,
}

impl MemoryPolicy {
    pub const KEEP: MemoryPolicy = MemoryPolicy {
        release_first: false,
        meshes: MeshUpload::AtLoad,
        idle_frames: None,
        idle_targets: None,
        release_meshes: None,
        shadow_casters: 64 << 20,
        kept_meshes: 256 << 20,
    };
    pub const SAVE: MemoryPolicy = MemoryPolicy {
        release_first: true,
        meshes: MeshUpload::FirstDraw,
        idle_frames: Some(600),
        idle_targets: None,
        release_meshes: None,
        shadow_casters: 16 << 20,
        kept_meshes: 128 << 20,
    };
}

/// The video memory held, in bytes, by what holds it. Counted from the
/// renderer's own objects: what the driver adds (alignment, the window's own
/// buffers) is not in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoMemory {
    /// The picture, the 3D's targets, their copies and every pass's.
    pub targets: u64,
    /// Sprites and model textures (render targets are in `targets`).
    pub textures: u64,
    /// Meshes resident for the GPU T&L.
    pub meshes: u64,
    /// The frame's vertex and instance buffers, and the triangles of the
    /// sun's casters.
    pub buffers: u64,
}

impl VideoMemory {
    pub fn total(&self) -> u64 {
        self.targets + self.textures + self.meshes + self.buffers
    }
}

pub(super) struct Memory {
    pub policy: MemoryPolicy,
    /// The factor on the render scale a GPU without room asked for.
    pub fit: f32,
    /// The factor on the shadow maps' sides.
    pub maps: f32,
    /// The targets are gone or refused: make them again at any size.
    pub stale: bool,
    pub errors: Arc<Errors>,
    /// This GPU refused something: no still caster is kept to be sent less
    /// often, or it would come back and be refused again.
    pub refused: bool,
    /// Bytes of mesh a frame's draws may send up before the others wait.
    pub mesh_budget: Option<u32>,
    /// The frame that sent the most: bytes, meshes, microseconds.
    pub mesh_burst: (u32, u32, u32),
    /// The most ever held, as [`PcRenderer::video_memory_peak`] says.
    pub peak: VideoMemory,
    /// Something was made since the memory was last measured.
    pub grown: bool,
    pub kept: KeptMeshes,
}

/// Which meshes' vertices the CPU still holds, and who reads them
/// ([`MemoryPolicy::release_meshes`]).
#[derive(Default)]
pub(super) struct KeptMeshes {
    /// Read on the CPU at least once: never let go of.
    pub read: RefCell<HashSet<u32>>,
    /// The others the GPU holds.
    pub up: HashMap<u32, Up>,
    /// Without vertices; `true`: someone asked for them.
    pub released: RefCell<HashMap<u32, bool>>,
    /// What changed since [`PcRenderer::take_mesh_changes`].
    pub changes: Vec<(ModelId, i64)>,
    /// The bytes held of meshes without vertices when this renderer took over
    /// from another: they come whole, once.
    pub short: HashMap<u32, usize>,
}

/// A mesh the GPU holds.
#[derive(Default)]
pub(super) struct Up {
    frames: u32,
    /// The GPU was asked since it went up, and answered that it had room.
    asked: bool,
    sure: bool,
}

impl KeptMeshes {
    /// Something on the CPU is about to read `id`'s vertices: whether they are
    /// there. If not, they are asked for.
    pub fn read(&self, id: u32) -> bool {
        if let Some(wanted) = self.released.borrow_mut().get_mut(&id) {
            *wanted = true;
            return false;
        }
        self.read.borrow_mut().insert(id);
        true
    }

    pub fn has_vertices(&self, id: u32) -> bool {
        !self.released.borrow().contains_key(&id)
    }

    /// `id` has new content, or none.
    pub fn forget(&mut self, id: u32) {
        self.up.remove(&id);
        self.released.get_mut().remove(&id);
    }

    /// `id`'s baked bytes, `len` of them, were uploaded.
    pub fn whole(&mut self, id: ModelId, len: usize) {
        if let Some(was) = self.short.remove(&id.0) {
            self.changes.push((id, len as i64 - was as i64));
        }
    }

    /// `id` is no more. What its copy grew by since the last
    /// [`PcRenderer::take_mesh_changes`] goes untold: whoever counts it takes
    /// off what they knew of.
    pub fn gone(&mut self, id: ModelId) {
        self.forget(id.0);
        self.short.remove(&id.0);
        self.changes.retain(|c| c.0 != id);
    }
}

impl Memory {
    pub fn new() -> Memory {
        Memory {
            policy: MemoryPolicy::KEEP,
            fit: 1.0,
            maps: 1.0,
            stale: false,
            errors: Arc::default(),
            refused: false,
            mesh_budget: None,
            mesh_burst: (0, 0, 0),
            peak: VideoMemory::default(),
            grown: false,
            kept: KeptMeshes::default(),
        }
    }
}

impl Memory {
    /// The most bytes of still casters to keep.
    pub fn shadow_casters(&self) -> u64 {
        if self.refused {
            0
        } else {
            self.policy.shadow_casters
        }
    }

    /// Whether `bytes` of mesh still fit in the frame's budget, for a draw
    /// that need not wait when they don't ([`Memory::admits`] for one that
    /// does).
    pub fn has_room(&self, bytes: u32, times: &PcFrameTimes) -> bool {
        let full = |b| times.mesh_uploads > 0 && times.mesh_upload_bytes.saturating_add(bytes) > b;
        !self.mesh_budget.is_some_and(full)
    }

    /// [`has_room`](Self::has_room) for a run of kept plants, which has
    /// another way to be drawn: plants take at most half of the budget, so
    /// that meshes, which have none, are not left to wait for them. The first
    /// run of a frame may pass that half, as a mesh may pass the whole.
    pub fn has_room_for_plants(&self, bytes: u32, times: &PcFrameTimes) -> bool {
        let sent = times.plant_upload_bytes;
        let over_half = |b| sent > 0 && sent.saturating_add(bytes) > b / 2;
        self.has_room(bytes, times) && !self.mesh_budget.is_some_and(over_half)
    }

    /// Whether a mesh of `bytes` may go up for a draw of this frame; else the
    /// draw waits, and is counted. The first of a frame always may, whatever
    /// its size.
    pub fn admits(&self, bytes: u32, times: &mut PcFrameTimes) -> bool {
        if !self.has_room(bytes, times) {
            times.meshes_waiting += 1;
            return false;
        }
        true
    }
}

/// What wgpu told this device's owner since the last answer.
#[derive(Default)]
pub(super) struct Errors {
    refused: AtomicBool,
    /// Something was refused: what uses it is an error too, not a bug.
    follow_on: AtomicBool,
}

pub(super) fn texture_bytes(t: &wgpu::Texture) -> u64 {
    let size = t.size();
    let format = t.format();
    let (bw, bh) = format.block_dimensions();
    let texel = match format {
        wgpu::TextureFormat::Depth24Plus => 4,
        f => f.block_copy_size(None).unwrap_or(4),
    };
    let level = |l: u32| {
        let of = |v: u32, b: u32| u64::from((v >> l).max(1).div_ceil(b));
        of(size.width, bw) * of(size.height, bh)
    };
    (0..t.mip_level_count()).map(level).sum::<u64>()
        * u64::from(texel)
        * u64::from(size.depth_or_array_layers)
        * u64::from(t.sample_count())
}

pub(super) fn view_bytes(v: &wgpu::TextureView) -> u64 {
    texture_bytes(v.texture())
}

impl PcRenderer {
    /// How the renderer holds video memory; a host sets it once, before the
    /// first asset.
    pub fn set_memory_policy(&mut self, policy: MemoryPolicy) {
        self.memory.policy = policy;
    }

    pub fn memory_policy(&self) -> MemoryPolicy {
        self.memory.policy
    }

    /// Let a frame's draws send at most `bytes` of new meshes up, so that a
    /// view full of them doesn't hold one frame: the others are **not
    /// drawn** until a later frame has room ([`PcFrameTimes::meshes_waiting`]).
    /// `None`, the default: every mesh drawn is there at once. Without effect
    /// under [`MeshUpload::AtLoad`].
    pub fn set_mesh_upload_budget(&mut self, bytes: Option<u32>) {
        self.memory.mesh_budget = bytes;
    }

    /// The frame whose draws sent the most meshes up so far: their bytes, how
    /// many, and the microseconds that took.
    pub fn mesh_upload_burst(&self) -> (u32, u32, u32) {
        self.memory.mesh_burst
    }

    /// The video memory held now.
    pub fn video_memory(&self) -> VideoMemory {
        let own = [&self.offscreen_tex, &self.depth_tex];
        let vi = self.vi_tex.as_ref();
        let mut targets: u64 = own.into_iter().chain(vi).map(texture_bytes).sum();
        targets += self.water.target_bytes();
        targets += self.scene.as_ref().map_or(0, |s| s.bytes());
        if let Some(m) = &self.msaa_targets {
            targets += m.bytes();
        }
        if let Some(s) = &self.second {
            targets += texture_bytes(&s.tex) + view_bytes(&s.depth_view);
        }
        for t in self.targets.values() {
            targets += texture_bytes(&t.tex) + view_bytes(&t.depth_view);
        }
        targets += self.pass_bytes();
        // The window's picture on the GL backend is a texture of wgpu's (WebGPU's is
        // the browser's own).
        if let Some(s) = self.surface.as_ref().filter(|_| self.webgl2) {
            targets += u64::from(s.config.width) * u64::from(s.config.height) * 4;
        }
        let textures = self
            .sprites
            .iter()
            .filter(|(id, _)| !self.targets.contains_key(id))
            .map(|(_, s)| {
                // The chain beside level 0 is a texture of its own.
                let mips = s
                    .mip_view
                    .as_ref()
                    .filter(|m| m.texture() != s.view.texture());
                view_bytes(&s.view) + mips.map_or(0, view_bytes)
            })
            .sum::<u64>()
            + self.palettes.bytes();
        VideoMemory {
            targets,
            textures,
            meshes: self.resident_mesh_bytes(),
            buffers: self.instance_capacity
                + self.tri_capacity
                + self.tri2d_buf.as_ref().map_or(0, |b| b.size())
                + self.sun_casters.bytes(),
        }
    }

    /// A number that changes when the renderer made or freed a texture or made
    /// a frame buffer bigger (the Web's build counts them; meshes:
    /// [`mesh_buffers_created`](Self::mesh_buffers_created)): time to ask the GPU
    /// whether it had room.
    pub fn allocations(&self) -> u64 {
        let textures = self.device.get_internal_counters().hal.textures.read() as u64;
        let buffers = [
            self.instance_capacity,
            self.tri_capacity,
            self.tri2d_buf.as_ref().map_or(0, |b| b.size()),
            self.sun_casters.bytes(),
        ];
        let mix = |h: u64, v: u64| (h ^ v).wrapping_mul(0x100_0000_01b3).rotate_left(23);
        buffers.into_iter().fold(textures, mix)
    }

    /// The most video memory held so far: at the end of a frame, before an
    /// asset or a set of targets is let go of (a load that no frame drew), and
    /// with two sets of targets side by side where a new size makes the new
    /// ones first. What a pass makes and lets go of within one frame is not
    /// in it.
    pub fn video_memory_peak(&self) -> VideoMemory {
        let now = self.video_memory();
        if self.memory.grown && now.total() > self.memory.peak.total() {
            return now;
        }
        self.memory.peak
    }

    /// Something is about to be let go of: this may have been the most held.
    pub(super) fn note_growth(&mut self) {
        if std::mem::take(&mut self.memory.grown) {
            self.note_beside(0);
        }
    }

    /// `more` bytes of targets are held beside what
    /// [`video_memory`](Self::video_memory) counts.
    pub(super) fn note_beside(&mut self, more: u64) {
        let mut now = self.video_memory();
        now.targets += more;
        if now.total() > self.memory.peak.total() {
            self.memory.peak = now;
        }
    }

    pub(super) fn note_memory(&mut self) {
        self.memory.grown = false;
        self.note_beside(0);
        let t = &self.last_times;
        if t.mesh_upload_bytes > self.memory.mesh_burst.0 {
            self.memory.mesh_burst = (t.mesh_upload_bytes, t.mesh_uploads, t.mesh_upload_us);
        }
    }

    /// The 3D draws into targets of its own: a smaller
    /// [`set_memory_fit`](Self::set_memory_fit) then holds less.
    pub fn scene_apart(&self) -> bool {
        self.scene.is_some()
    }

    /// Draw the 3D at `scene` × its render scale from the next
    /// [`rebuild_targets`](Self::rebuild_targets) on, and the shadow maps at
    /// `maps` × their size: the GPU had no room for more.
    /// [`render_scale`](Self::render_scale) and the quality stay the player's.
    pub fn set_memory_fit(&mut self, scene: f32, maps: f32) {
        self.memory.fit = scene.clamp(0.25, 1.0);
        self.memory.maps = maps.clamp(0.125, 1.0);
        self.memory.stale = true;
    }

    /// The texels per side of a shadow map of `size`, with the memory there is.
    pub(super) fn fit_map(&self, size: u32) -> u32 {
        ((size as f32 * self.memory.maps) as u32).max(size.min(128))
    }

    /// The 3D's factor [`set_memory_fit`](Self::set_memory_fit) gave.
    pub fn memory_fit(&self) -> f32 {
        self.memory.fit
    }

    /// Let go of every target that a size makes. Nothing may be drawn until
    /// [`rebuild_targets`](Self::rebuild_targets); a browser frees the memory
    /// only between two of its tasks, so wait for some frames in between.
    pub fn release_targets(&mut self) {
        self.free_targets();
        self.memory.stale = true;
    }

    /// Make the targets again, at the size asked for last
    /// ([`set_internal_size`](Self::set_internal_size) does it too).
    pub fn rebuild_targets(&mut self) {
        self.memory.stale = true;
        let (w, h) = self.internal_size;
        self.set_internal_size(w, h);
    }

    /// The targets of the current size, freed on the GPU as soon as the last
    /// frame that used them is through.
    pub(super) fn free_targets(&mut self) {
        // What a finished frame still held.
        self.poll_gpu();
        let vi = self.vi_tex.take();
        for t in [&self.offscreen_tex, &self.depth_tex]
            .into_iter()
            .chain(&vi)
        {
            t.destroy();
        }
        self.water.destroy_targets();
        if let Some(s) = self.scene.take() {
            s.destroy();
        }
        if let Some(m) = self.msaa_targets.take() {
            m.color.texture().destroy();
            m.depth_tex.destroy();
        }
        self.release_passes();
        self.poll_gpu();
    }

    /// The frame's vertex and instance buffers are made again when a draw
    /// next needs them.
    fn forget_frame_buffers(&mut self) {
        (self.instance_capacity, self.tri_capacity) = (0, 0);
        self.tri2d_buf = None;
        self.sun_casters.clear();
    }

    fn poll_gpu(&self) {
        let _ = self.device.poll(wgpu::PollType::Poll);
    }

    /// The picture's own targets at `size`.
    pub(super) fn make_picture(&mut self, size: (u32, u32)) {
        self.note_growth();
        if self.memory.policy.release_first {
            self.free_targets();
        }
        let (tex, view, depth, depth_tex) = create_targets(&self.device, size, self.view_formats);
        if !self.memory.policy.release_first {
            self.note_beside(texture_bytes(&tex) + texture_bytes(&depth_tex));
        }
        self.memory.grown = true;
        self.blit_bind_group = super::create_blit_bind_group(
            &self.device,
            &self.sprite_bgl,
            &view,
            &self.blit_sampler,
        );
        self.offscreen_tex = tex;
        self.offscreen_view = view;
        self.depth_view = depth;
        self.depth_tex = depth_tex;
        self.vi_tex = None;
    }

    /// The targets the full-screen passes made for themselves.
    fn pass_bytes(&self) -> u64 {
        let hdr = (self.hdr_sets.iter()).chain(&self.parked.sets).flatten();
        let ao = [&self.ao_pass, &self.ao_pass_ms].into_iter().flatten();
        let maps = [&self.shadow_map, &self.shadow_map_ms]
            .into_iter()
            .flatten();
        ao.chain(hdr.clone().map(|s| &s.ao))
            .map(|p| p.bytes())
            .sum::<u64>()
            + maps
                .chain(hdr.map(|s| &s.map))
                .map(|p| p.bytes())
                .sum::<u64>()
            + self
                .atmos_passes
                .iter()
                .chain(&self.parked.atmos)
                .flatten()
                .map(|p| p.bytes())
                .sum::<u64>()
            + [&self.post_pass, &self.parked.post]
                .into_iter()
                .flatten()
                .map(|p| p.bytes())
                .sum::<u64>()
            + self.post_scaled.as_ref().map_or(0, |p| p.bytes())
            + self.layer.as_ref().map_or(0, |l| l.bytes())
            + self.linear_gpu.as_ref().map_or(0, |p| p.bytes())
            + self.blend_gpu.as_ref().map_or(0, |p| p.bytes())
            + self.cvd.as_ref().map_or(0, |p| p.bytes())
            + self.stereo_pass.as_ref().map_or(0, |p| p.bytes())
            + self.cascade_atlas.as_ref().map_or(0, |a| a.bytes())
    }

    /// Let go of them: each pass makes its own again when it runs.
    fn release_passes(&mut self) {
        for p in [&mut self.ao_pass, &mut self.ao_pass_ms]
            .into_iter()
            .flatten()
        {
            p.invalidate();
        }
        for p in [&mut self.shadow_map, &mut self.shadow_map_ms]
            .into_iter()
            .flatten()
        {
            p.release();
        }
        // The sun's cascades: drawn into a new atlas by the next frame that
        // reads them, and the composites' groups bind the scene's depth.
        if let Some(a) = &mut self.cascade_atlas {
            a.release();
        }
        for c in &mut self.cascade_maps {
            c.invalidate();
        }
        let parked = &mut self.parked;
        for s in self.hdr_sets.iter_mut().chain(&mut parked.sets).flatten() {
            s.ao.invalidate();
            s.map.release();
        }
        let atmos = self.atmos_passes.iter_mut().chain(&mut parked.atmos);
        for p in atmos.flatten() {
            p.release();
        }
        for p in [&mut self.post_pass, &mut parked.post]
            .into_iter()
            .flatten()
        {
            p.release();
        }
        if let Some(p) = &mut self.post_scaled {
            p.release();
        }
        self.layer = None;
        if let Some(p) = &mut self.linear_gpu {
            p.release(&self.device);
        }
        if let Some(p) = &mut self.blend_gpu {
            p.release();
        }
        if let Some(p) = &mut self.cvd {
            p.release();
        }
        if let Some(p) = &mut self.stereo_pass {
            p.release();
        }
    }

    /// Hear of what the GPU refuses instead of stopping at it: an allocation
    /// is remembered for [`take_refused`](Self::take_refused), and the errors
    /// of drawing with it are let go until then. Any other error stops the
    /// program as before. For a device of our own.
    pub fn watch_memory(&self) {
        let errors = self.memory.errors.clone();
        let lost = self.lost_flag();
        let browser = self.device.adapter_info().backend == wgpu::Backend::BrowserWebGpu;
        self.device
            .on_uncaptured_error(Arc::new(move |e: wgpu::Error| {
                if matches!(e, wgpu::Error::OutOfMemory { .. }) {
                    errors.refused.store(true, Ordering::Relaxed);
                    errors.follow_on.store(true, Ordering::Relaxed);
                } else if !browser
                    && !errors.follow_on.load(Ordering::Relaxed)
                    && !lost.load(Ordering::Relaxed)
                {
                    // (The browser's WebGPU says these on the console itself.)
                    panic!("wgpu error: {e}");
                }
            }));
    }

    /// The GPU refused an allocation since the last call, as far as wgpu was
    /// told ([`watch_memory`](Self::watch_memory)). WebGL2 tells only its
    /// context (`getError`), which the page asks.
    pub fn take_refused(&self) -> bool {
        self.memory.errors.refused.swap(false, Ordering::Relaxed)
    }

    /// The host asks the GPU now whether it had room for what is there.
    pub fn memory_asked(&mut self) {
        self.memory
            .kept
            .up
            .values_mut()
            .for_each(|u| u.asked = true);
    }

    /// It had, for what was there at [`memory_asked`](Self::memory_asked).
    /// Everything refused was made again: errors are errors from here on.
    pub fn memory_is_fine(&mut self) {
        self.memory.errors.follow_on.store(false, Ordering::Relaxed);
        let up = self.memory.kept.up.values_mut();
        up.for_each(|u| u.sure |= u.asked);
    }

    /// `end_frame`'s share of [`MemoryPolicy::release_meshes`].
    pub(super) fn release_read_meshes(&mut self) {
        let (Some(frames), Some(gpu)) = (self.memory.policy.release_meshes, &self.gpu) else {
            return;
        };
        let k = &mut self.memory.kept;
        let read = k.read.get_mut();
        for (&id, (tmdl, layout)) in &mut self.meshes {
            let on_gpu = |s| gpu.has_mesh(super::gpu_tnl::mesh_key(id, s));
            if read.contains(&id)
                || !layout.has_vertices()
                || tmdl.is_empty()
                || !super::gpu_tnl::slots(layout).all(on_gpu)
            {
                k.up.remove(&id);
                continue;
            }
            let up = k.up.entry(id).or_default();
            up.frames = up.frames.saturating_add(1);
            if up.frames <= frames || !up.sure {
                continue;
            }
            k.up.remove(&id);
            let before = tmdl.len();
            let mut kept = Vec::new();
            *layout = Mesh::from_layout(tmdl, layout)
                .without_vertices(tmdl, &mut |part| kept.extend_from_slice(part));
            kept.shrink_to_fit();
            *tmdl = kept;
            k.released.get_mut().insert(id, false);
            k.changes
                .push((ModelId(id), tmdl.len() as i64 - before as i64));
        }
    }

    /// The meshes something on the CPU wanted to read after their vertices
    /// were let go of: read their baked bytes again, and
    /// [`refill_mesh`](Self::refill_mesh). Each is told whenever it was wanted
    /// since the last call.
    pub fn take_wanted_meshes(&mut self) -> Vec<ModelId> {
        let released = self.memory.kept.released.get_mut();
        let wanted = |(id, w): (&u32, &mut bool)| std::mem::take(w).then_some(ModelId(*id));
        released.iter_mut().filter_map(wanted).collect()
    }

    /// The baked bytes of a mesh without vertices, the same it was uploaded
    /// with. The GPU's stay. Any other mesh is left as it is.
    pub fn refill_mesh(&mut self, id: ModelId, tmdl: Vec<u8>) {
        if self.memory.kept.has_vertices(id.0) {
            return;
        }
        let Ok(layout) = Mesh::from_tmdl(&tmdl).map(|m| m.layout(&tmdl)) else {
            return;
        };
        let more = tmdl.len() as i64 - self.mesh_bytes(id) as i64;
        self.meshes.insert(id.0, (tmdl, layout));
        let k = &mut self.memory.kept;
        k.forget(id.0);
        k.read.get_mut().insert(id.0);
        k.changes.push((id, more));
    }

    /// The bytes of every mesh's copy on the CPU.
    pub fn mesh_copies(&self) -> usize {
        self.meshes.values().map(|(b, _)| b.len()).sum()
    }

    /// How many bytes each mesh's copy on the CPU grew or shrank by since the
    /// last call.
    pub fn take_mesh_changes(&mut self) -> Vec<(ModelId, i64)> {
        std::mem::take(&mut self.memory.kept.changes)
    }

    /// Any mesh or frame buffer may be the refused one: each goes up again
    /// when it is next drawn. Kept meshes come back up to half of what they
    /// took the first time; the triangles of the sun's still casters don't
    /// while this renderer lives: they are sent each frame.
    pub fn forget_gpu_meshes(&mut self) {
        self.memory.refused = true;
        self.cut_kept_room();
        self.forget_frame_buffers();
        self.memory.kept.up.clear();
        if let Some(g) = &mut self.gpu {
            // (One without vertices went up long ago, and the GPU had room.)
            let kept = &self.memory.kept;
            g.forget_meshes(|id| !kept.has_vertices(id));
        }
    }

    /// Ready once the GPU process has gone through everything asked so far:
    /// what it refused is in [`take_refused`](Self::take_refused) by then
    /// (WebGPU, whose errors come later).
    pub fn memory_answer(&self) -> impl Future<Output = ()> + 'static {
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let errors = self.memory.errors.clone();
        let answer = scope.pop();
        async move {
            if answer.await.is_some() {
                errors.refused.store(true, Ordering::Relaxed);
            }
        }
    }

    /// The device is gone, as far as wgpu was told (WebGPU, the PC).
    pub fn device_lost(&self) -> bool {
        self.lost_flag().load(Ordering::Relaxed)
    }
}
