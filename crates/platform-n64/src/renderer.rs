//! RDP sprite renderer via the shim's `rdpq` wrappers, plus gouraud
//! triangles for the engine's software-T&L 3D (`trino_core::render3d`).

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::ffi::c_void;
use core::sync::atomic::{AtomicU32, Ordering};

use trino_core::math3d::to_i32;
use trino_core::mem::{TrimWindow, shrink_to};
use trino_core::memo::{self, MemoKey, MemoSlot, words_eq};
use trino_core::perf::RenderProfile;
use trino_core::render3d::{
    Camera3, DEFAULT_LIGHT, Light, MAX_JOINTS, Mesh, MeshLayout, Ring, RspDraw, RspPan, RspPart,
    ScreenTri, TexBind, TexWrap, TnlContext, TnlScratch, TnlStats, WaterRsp, face_normal,
    flat_normal, flat_ratios, painter_index, painter_key, ring_on_rsp, ripple_over_surface,
    rsp_band, rsp_color, rsp_color_terms, rsp_eligible_mv, rsp_hull_inside, rsp_mesh_supported,
    rsp_palette, rsp_part_bounds, rsp_rigid_check, rsp_rigid_draws, rsp_water_margin,
    rsp_water_mesh_check, water_plane, water_rings_with, water_rsp, water_rsp_frame, water_vertex,
};
use trino_core::shadow::{self as sh, BLOB_TEXTURE_SIZE, ShadowPlan};
use trino_core::surface::{place, uv_shift};
use trino_core::text::{BitmapFont, GlyphIndex};
use trino_core::{
    BillboardParams, Blend, Caps, Color, FontId, FrameStats, LightList, LocalLight, MAX_RIPPLES,
    Mat34, Material, ModelId, ModelParams, Renderer, Ripple, Shading, ShadowFrame, ShadowPlane,
    ShadowSettings, ShadowTier, SpriteId, SpriteParams, TexFilter, TextParams, Transform3, Vec2,
    Vec3, WaterState,
};

use crate::rsp::{self, RspMesh};
use crate::runtime::now_us;
use crate::{ffi, prof};

/// Internal resolution the T&L projects to.
const SCREEN: Vec2 = Vec2::new(320.0, 240.0);

struct SpriteEntry {
    ptr: *mut c_void,
    /// Width and height in texels (an RSP textured draw scales its UVs).
    size: [f32; 2],
}

pub struct N64Renderer {
    sprites: BTreeMap<u32, SpriteEntry>,
    /// TMDL blobs with their validated layout (parsed once, at register).
    meshes: BTreeMap<u32, (Vec<u8>, MeshLayout)>,
    /// Glyph tables by font handle (atlas = sprite with the same handle).
    fonts: BTreeMap<u32, Rc<FontEntry>>,
    frame_stats: FrameStats,
    last_stats: FrameStats,
    /// Current model batch: consecutive `draw_model` calls depth-sort
    /// together; flushed on sprite draws, camera changes and `end_frame`.
    pending_tris: Vec<ScreenTri>,
    /// Texture per pending triangle (parallel; filled once a textured draw
    /// joins the batch).
    /// What each pending triangle samples (sprite, clamp = billboard
    /// addressing, filter, detail layer).
    pending_tex: Vec<Option<TexBind>>,
    /// What `TexFilter::Default` means (`set_texture_filter`): the RDP's
    /// 3-point bilinear unless the game says otherwise.
    tex_filter: TexFilter,
    /// Draw order of the pending batch: (texture group, painter key).
    order: Vec<(u64, u64)>,
    camera: Camera3,
    light: Light,
    /// Local lights of this frame (per vertex, `Caps::N64` cap). A draw
    /// one reaches runs the CPU T&L (`RspReject::LocalLight`).
    locals: LightList,
    /// This frame's layered poses (`push_pose`, issue #112): cleared at
    /// `begin_frame`, empty on the base console (its tier folds every pose
    /// into an `AnimRef`).
    poses: Vec<trino_core::anim::AnimPose>,
    /// What layered poses keep across frames (issue #136): inertial
    /// offsets, additive references. Never allocated on the base console.
    pose_cache: trino_core::render3d::PoseCache<Vec<trino_core::render3d::PoseCacheEntry>>,
    /// T&L constants of `camera` + `light` + `locals`, rebuilt when one
    /// changes.
    tnl_ctx: TnlContext,
    /// The T&L's working memory, reused by every draw (boxed: ~9 KB).
    tnl_scratch: Box<TnlScratch>,
    caps: Caps,
    /// Stage/model timing on the console clock while profiling is on.
    profile: Option<RenderProfile>,
    /// RSP copies of the meshes the overlay can draw (`rsp.rs`), by `(model,
    /// slot)`: slot 0 is a whole mesh; a model with submeshes (ADR 0059) has
    /// one copy per submesh under slots 1.. and none whole.
    rsp_meshes: BTreeMap<u32, RspMesh>,
    /// The RSP copies of a model with submeshes, one per submesh `(model,
    /// slot, copy)` with slot 1 and up (ADR 0059). A short list, not a second
    /// map: its few entries are scanned, and the map's code is not built twice.
    rsp_parts: Vec<(u32, u8, RspMesh)>,
    /// A mesh with submeshes was registered: a draw looks its model up
    /// before drawing (a game without them pays one flag test per draw).
    ranged: bool,
    /// Send eligible draws to the RSP overlay (`set_rsp`; on by default).
    rsp_on: bool,
    /// RSP draw commands of the pending batch: submitted right after the
    /// batch's CPU triangles, so on equal depth they win like the last
    /// drawn surfaces of a painter-sorted batch do (a door on a wall).
    /// A colored command (`rsp::COLORED` in word 0) is followed by one more
    /// entry carrying its `rsp::color_words` (no field of its own: a new
    /// field in this struct moved hot data and cost every RSP draw, measured).
    pending_rsp: Vec<[u32; rsp::DRAW_WORDS]>,
    /// The overlay's cull mode for back faces: `RDPQ_Triangle_Send_Async`'s
    /// v0, where 0 culls Trino's back faces (its "front" is the opposite
    /// winding; 1 culled every front face, measured) and 2 culls nothing.
    rsp_cull: u32,
    /// Stream RSP draws to the overlay as they come (when no CPU triangle
    /// is pending in the batch) instead of at the batch flush: the RSP then
    /// rasterizes while the CPU is still issuing draws. Off by default:
    /// at equal depth an RSP draw no longer wins over a CPU triangle that
    /// comes later in the same batch (castle64's door-on-wall).
    rsp_stream: bool,
    /// This frame's water clock and ripples (`set_water`, cleared at
    /// `begin_frame`).
    water_state: WaterState,
    /// The batch's water triangles and what each samples (with its detail
    /// layer's scroll): drawn after the batch's CPU triangles and RSP
    /// commands, far to near, blending over them without writing depth.
    pending_water: Vec<ScreenTri>,
    pending_water_tex: Vec<Option<TexBind>>,
    /// Last frames' RSP commands by draw (`trino_core::memo`): a draw that
    /// repeats under an unchanged camera and light skips the eligibility
    /// test and the command build (~100 µs each on the console).
    /// Each entry is the command plus its [`RspPan`] (`MEMO_WORDS`): a
    /// camera that only moves (pan, zoom along the view axis) patches the
    /// command's translation instead of rebuilding it.
    memo: Vec<MemoSlot<MEMO_WORDS>>,
    /// Bumped whenever the view's rotation or focal, the light, the meshes
    /// or the cull mode change: older memo entries then never match.
    memo_gen: u32,
    /// Flat RSP copies (`rsp::build_flat`) by mesh and scale ratios
    /// (`flat_ratios`), baked the first time a mesh is drawn `Shading::Flat`
    /// on the RSP under them (`None`: it can't have one). Last:
    /// the hot fields above keep their offsets.
    rsp_flat: FlatCopies,
    /// Rigid skinned meshes' RSP parts (`rsp::build_part`), one per joint, and
    /// their bind-pose spheres (`rsp_part_bounds`): a posed draw becomes a
    /// command per joint on screen (`rsp_rigid_draws`).
    rsp_rigid: BTreeMap<u32, Rc<RigidCopy>>,
    /// Water surfaces' RSP copies (`rsp_trino_water`; `None`: the mesh can't have
    /// one), baked on their first water draw.
    rsp_water: BTreeMap<u32, Option<RspMesh>>,
    /// The batch's RSP water commands and their entries (`rsp::water_block`
    /// and ripple deltas live in `water_arena`), drawn first in the water
    /// bucket.
    pending_water_rsp: Vec<[[u32; rsp::DRAW_WORDS]; 2]>,
    water_arena: WaterArena,
    /// The batch's RSP ring commands (`rsp::WATER_RING`), drawn after its
    /// water surfaces like the CPU path's rings.
    pending_ring_rsp: Vec<[[u32; rsp::DRAW_WORDS]; 2]>,
    /// Water draws remembered across frames ([`WaterMemo`]).
    water_memo: Vec<WaterMemo>,
    /// The water binding the last RSP water command set (`submit_water`;
    /// zeros once anything else may have changed the mode or TMEM).
    water_bound: [u32; 4],
    /// The frame's water material state ([`WaterNow`]) and the frame count
    /// it belongs to.
    water_now: Option<Box<WaterNow>>,
    water_frame_no: u32,
    /// The memo of the water draw the CPU path is drawing (to remember a
    /// cull).
    water_cpu_memo: Option<usize>,
    /// Replaced water commands, dropped a few frames later
    /// ([`WaterCmd::block`] is RSP memory): (frame, command).
    water_grave: Vec<(u32, alloc::boxed::Box<WaterCmd>)>,
    /// [`RigidScratch`] (none until the first rigid draw).
    rigid_scratch: Option<Box<RigidScratch>>,
    /// A ring's angles in fixed point (`rsp::ring_unit`).
    ring_unit: [[i32; 2]; trino_core::render3d::RING_SEGMENTS + 1],
    /// What unloaded asset groups freed, kept until the frames that could
    /// still draw from it are done (the RDP reads sprites and the RSP mesh
    /// copies from RDRAM while a frame drains): (frame, what).
    grave: Vec<(u32, Grave)>,
    /// This frame's shadows (`set_shadows`, `set_shadow_receivers`;
    /// cleared at `begin_frame`; boxed: its receivers are ~1.3 KB), the
    /// batch's blob casters (built all at once at the flush: the blob code
    /// stays out of the I-cache between the RSP draws) and planar shadow
    /// triangles, drawn after its opaque ones and before its water, and
    /// the blob textures by softness (uncached I8, never freed: a frame in
    /// flight may read one). Last: the hot fields above keep their offsets.
    shadows: Box<ShadowFrame>,
    pending_blobs: Vec<PendingBlob>,
    pending_shadow: Vec<ScreenTri>,
    blob_tex: Vec<(u8, *mut u8)>,
    /// The batch buffers' peaks over a window of frames ([`TRIM_FRAMES`]):
    /// at its end, the ones holding far more than that give it back
    /// (GitHub #110; `trim_to`).
    trim: TrimWindow<TRIM_BUFS>,
    /// The CPU batch's size [`N64Renderer::reserve_batch`] asked for: the
    /// trim never goes below it (a shrink there would bring back the
    /// doubling `reserve_batch` avoids).
    batch_floor: u32,
    /// Buffers the trim shrank since boot (the self-test logs it).
    trims: u32,
    /// The batch's additive triangles (`Blend::Add`, ADR 0043 §2) and what
    /// each samples: drawn last, with the RDP's additive blender, z-tested
    /// and not written. Last in the struct: the hot fields keep their
    /// offsets.
    pending_add: Vec<ScreenTri>,
    pending_add_tex: Vec<Option<TexBind>>,
    /// Inside [`Self::draw_additive`]: the draw underneath is the plain one.
    adding: bool,
}

/// Batch buffer groups [`N64Renderer::trim`] follows: the CPU triangles
/// (`pending_tris`, `pending_tex`, `order`), the RSP commands, the blob
/// casters, the planar shadow triangles, the water triangles (and
/// `order` again), the water's and the rings' RSP commands.
const TRIM_BUFS: usize = 7;
/// Frames in a trim window (2 s at 60 fps): a buffer shrinks to what the
/// last window used at most once a window, and only when it holds more
/// than twice that and [`TRIM_FLOOR`] beyond it.
const TRIM_FRAMES: u16 = 120;
/// Spare bytes a batch buffer may keep for good.
const TRIM_FLOOR: usize = 16 * 1024;

/// A blob caster of the batch: its bounding sphere (world) and the blob's
/// radius ([`ShadowFrame::blob`]).
#[derive(Clone, Copy)]
struct PendingBlob {
    center: Vec3,
    radius: f32,
    blob: f32,
}

/// Freed RDRAM that waits a few frames ([`N64Renderer::grave`]).
enum Grave {
    Sprite(*mut c_void),
    Rsp(RspMesh),
    Rigid(Rc<RigidCopy>),
}

impl Grave {
    /// Free it now; `Err` gives it back when something still holds it.
    fn free(self) -> Result<(), Grave> {
        match self {
            Grave::Sprite(ptr) => unsafe { ffi::trino_sprite_free(ptr) },
            Grave::Rsp(m) => m.free(),
            Grave::Rigid(rc) => match Rc::try_unwrap(rc) {
                Ok(copy) => copy.parts.into_iter().flatten().for_each(RspMesh::free),
                Err(rc) => return Err(Grave::Rigid(rc)),
            },
        }
        Ok(())
    }
}

/// Frames a freed asset waits ([`Grave`]), like replaced water commands.
const GRAVE_FRAMES: u32 = 4;

/// Memo slots (312 bytes each), in sets of `memo::WAYS`: a direct-mapped
/// memo of 1024 slots left ~5 pairs of a 100-draw frame sharing a slot,
/// rebuilding each other every frame (GitHub #139).
const MEMO_SLOTS: usize = 1024;
/// The memo on the base N64 (4 MB): 496 slots (~153 KB instead of ~312 KB),
/// 124 sets of [`memo::WAYS`]. The gated scenes draw at most ~70–100 draws
/// a frame (Solid Eleven's match; castle64 ~27), and a set's LRU keeps a
/// frame's draws (GitHub #139): 100 draws over 144 sets leave a set with
/// more than four about once in ten frames' layouts. 768 direct-mapped
/// slots of 308 bytes had fit; the 4-byte LRU stamp left the self-test's
/// top free block 40 KB on CI's layout, under the palette meshes' 16 KB
/// plus fragmentation, so the slots went down rather than the margin (#110,
/// #67). 640 → 576 paid for the audio's code (Bongo-Kart #175–#179: the
/// top block 46.7 → 66 KB before the palette meshes); 576 → 568 for the
/// surface layers' code (ADR 0047: the top block 54 888 → 54 568 bytes
/// failed a 10 KB allocation of the palette meshes; two sets, ~2.5 KB);
/// 568 → 536 for the ribbons' module (ADR 0058): adding code to `trino-core`
/// re-cut Thin-LTO and the image grew 176 bytes with no ribbon code in it
/// (`math3d::sqrt` and `anim::ik::solve` inlined differently), which put the
/// top block at 51 208 bytes and failed the same 10 KB allocation; eight sets,
/// ~9.9 KB, bring it back to ~61 KB. 536 → 528 for the submeshes' code (ADR 0059:
/// the image grew 7.9 KB, 6.6 KB of it code, and the top block went 50 168 →
/// 45 832 bytes before the palette meshes at 568 and failed a 10 KB allocation;
/// 568 → 544 first, then 528 once the next step's 46 KB block was 632 bytes
/// short; the self-test's palette blobs were also built at their size then),
/// and the model markers' queries (ADR 0057: +8 KB of linked code) with them:
/// 536 → 528 for the two together. 528 → 496 once both were in the image (the
/// markers' code, 13.6 KB of linked text and data, took the top block before the
/// palette meshes from 62 824 to 47 976 bytes, 1.5 KB over the 46 488-byte
/// allocation after them, and a 10 KB one failed); eight sets, ~9.9 KB.
const MEMO_SLOTS_BASE: usize = 496;
/// A memo entry: the command, then `RspPan` (s, q, r2) and the view
/// translation the command was made for, as float bits, then a colored
/// command's color words (`rsp::color_words`) or a textured command's
/// entry up to its binding (`rsp::tex_entry`).
const MEMO_WORDS: usize = rsp::DRAW_WORDS + 10 + MEMO_ENTRY;
/// Words of a textured command's entry the memo keeps.
const MEMO_ENTRY: usize = rsp::TEX_BIND + 3;
/// Where a colored command's color words sit in a memo entry.
const MEMO_COLOR: usize = rsp::DRAW_WORDS + 10;
/// Where the view translation sits in a memo entry.
const MEMO_T: usize = rsp::DRAW_WORDS + 7;
/// A memo entry's word 0 for a draw the CPU path culled whole (no command:
/// real commands' word 0 is a cull mode and flags below 0x1000).
const MEMO_CULLED: u32 = 0xC011_ED00;

impl N64Renderer {
    /// Start timing every stage and model (see `trino_core::perf`).
    /// Give the per-batch buffers' memory back to the heap (GitHub #110):
    /// a big frame grows them for good, and on the base N64 the holes they
    /// leave fragment the 4 MB heap. Call between frames (the buffers are
    /// empty then); the next batch grows them again as it needs.
    pub fn trim_buffers(&mut self) {
        fn drop_empty<T>(v: &mut Vec<T>) {
            if v.is_empty() {
                *v = Vec::new();
            }
        }
        drop_empty(&mut self.pending_tris);
        drop_empty(&mut self.pending_tex);
        drop_empty(&mut self.order);
        drop_empty(&mut self.pending_rsp);
        drop_empty(&mut self.pending_water);
        drop_empty(&mut self.pending_water_tex);
        drop_empty(&mut self.pending_water_rsp);
        drop_empty(&mut self.pending_ring_rsp);
        drop_empty(&mut self.pending_blobs);
        drop_empty(&mut self.pending_shadow);
        drop_empty(&mut self.pending_add);
        drop_empty(&mut self.pending_add_tex);
        // And the heap's free top back to sbrk, so the next big block can
        // use it (`runtime::heap_trim`).
        crate::runtime::heap_trim();
    }

    /// Size the CPU batch for `tris` triangles before a frame that needs
    /// them, exactly and without a transient copy: a `Vec` that doubles
    /// from 512 to 1 024 triangles holds its old 45 KB block while it asks
    /// for a 90 KB one, which a fragmented base N64 heap doesn't have, and
    /// the two together set the self-test's heap peak (#110, #67). Empty
    /// buffers only (call between frames); bigger ones stay as they are.
    pub fn reserve_batch(&mut self, tris: usize) {
        fn exact<T>(v: &mut Vec<T>, n: usize) {
            if v.is_empty() && v.capacity() < n {
                // Free the old block first: `*v = with_capacity` would
                // allocate the new one before dropping it.
                *v = Vec::new();
                *v = Vec::with_capacity(n);
            }
        }
        self.batch_floor = tris.min(u32::MAX as usize) as u32;
        exact(&mut self.pending_tris, tris);
        exact(&mut self.order, tris);
        if self.pending_tex.capacity() > 0 {
            exact(&mut self.pending_tex, tris);
        }
    }

    /// Shrink the batch buffers that held far more than the last trim
    /// window used (`peaks`, [`TrimWindow`]): a big frame no longer keeps
    /// its memory for good (GitHub #110: 16 rigid models in one frame left
    /// ~24 KB behind). `Vec::shrink_to` reallocs in place on newlib (the
    /// block's tail goes back to the heap), so it needs no second block.
    #[cold]
    #[inline(never)]
    fn trim_to(&mut self, peaks: [u32; TRIM_BUFS]) {
        fn trim<T>(v: &mut Vec<T>, peak: u32, n: &mut u32) {
            if !v.is_empty() {
                return;
            }
            if let Some(to) = shrink_to(v.capacity(), peak, core::mem::size_of::<T>(), TRIM_FLOOR) {
                v.shrink_to(to);
                *n += 1;
            }
        }
        // Commands are copied into rspq's buffer at submit, so nothing
        // queued points into these buffers.
        let tris = peaks[0].max(self.batch_floor);
        let n = &mut self.trims;
        trim(&mut self.pending_tris, tris, n);
        trim(&mut self.pending_tex, tris, n);
        trim(&mut self.order, tris.max(peaks[4]), n);
        trim(&mut self.pending_rsp, peaks[1], n);
        trim(&mut self.pending_blobs, peaks[2], n);
        trim(&mut self.pending_shadow, peaks[3], n);
        trim(&mut self.pending_water, peaks[4], n);
        trim(&mut self.pending_water_tex, peaks[4], n);
        trim(&mut self.pending_water_rsp, peaks[5], n);
        trim(&mut self.pending_ring_rsp, peaks[6], n);
    }

    /// Buffers the automatic trim shrank since boot.
    pub fn trims(&self) -> u32 {
        self.trims
    }

    /// Give the RSP mesh copies `bytes` of uncached RDRAM of their own
    /// (GitHub #110): call it at boot, before the first [`N64Renderer::new`]
    /// and any mesh, while the heap is still one block. Copies are carved
    /// from it by a free list, so their holes stay theirs; one that doesn't
    /// fit takes the heap as without an arena. Size it from the self-test's
    /// peak of live copies (`TRINO_HEAP … rsp=live/peak`); `trino.toml`'s
    /// `[n64] rsp_arena_kb` makes [`crate::N64Host::boot`] call it. `false`
    /// when the heap has no such block or an arena exists already.
    pub fn reserve_rsp_arena(bytes: u32) -> bool {
        crate::rsp::reserve_arena(bytes)
    }

    /// The RSP copies' memory: bytes alive, the most alive since boot,
    /// the arena's size, its bytes in use and its largest free block.
    pub fn rsp_copy_stats() -> [u32; 5] {
        crate::rsp::copy_stats()
    }

    /// Bytes the batch buffers hold now (their capacity), for the
    /// self-test's `TRINO_HEAP` lines.
    pub fn batch_bytes(&self) -> usize {
        fn b<T>(v: &Vec<T>) -> usize {
            v.capacity() * core::mem::size_of::<T>()
        }
        b(&self.pending_tris)
            + b(&self.pending_tex)
            + b(&self.order)
            + b(&self.pending_rsp)
            + b(&self.pending_blobs)
            + b(&self.pending_shadow)
            + b(&self.pending_water)
            + b(&self.pending_water_tex)
            + b(&self.pending_water_rsp)
            + b(&self.pending_ring_rsp)
            + b(&self.pending_add)
            + b(&self.pending_add_tex)
    }

    pub fn start_profile(&mut self) {
        self.profile = Some(RenderProfile::default());
        prof::start_window();
    }

    /// Print `p` (from [`Self::take_profile`]) as `scene`'s
    /// `TRINO_PERF_SCENE:` / `TRINO_PERF_MODEL:` lines; an instrumented
    /// build adds its counters to the scene line and its `--prof` mode's
    /// lines after them (issue #79). A plain build's text is exactly
    /// [`RenderProfile::write_report`]'s.
    pub fn write_report(
        &self,
        p: &RenderProfile,
        scene: &str,
        times: &trino_core::perf::FrameTimes,
        out: &mut alloc::string::String,
    ) {
        if !trino_core::trace::ENABLED {
            let _ = p.write_report(scene, times, out);
            return;
        }
        let extra = prof::fields(&prof::window(), p.frames);
        let _ = p.write_report_with(scene, times, &extra, out);
        out.push_str(&prof::window_report(scene, p.frames));
    }

    /// Stop profiling and hand back what was measured.
    pub fn take_profile(&mut self) -> Option<RenderProfile> {
        self.end_profile();
        self.profile.take()
    }

    /// Stop profiling and leave what was measured in place: read it with
    /// [`profile`](Self::profile), then [`clear_profile`](Self::clear_profile).
    /// A [`RenderProfile`] is 2 KB, and `N64Host::measure` holds its copy
    /// under the game's whole update and render (the 64 KB stack).
    pub fn end_profile(&mut self) {
        if self.profile.is_some() {
            prof::end_window();
        }
    }

    /// What [`end_profile`](Self::end_profile) stopped.
    pub fn profile(&self) -> Option<&RenderProfile> {
        self.profile.as_ref()
    }

    /// Forget the profile (the next frames aren't timed).
    pub fn clear_profile(&mut self) {
        self.profile = None;
    }

    fn rebuild_tnl(&mut self) {
        self.tnl_ctx = TnlContext::new(&self.camera, &self.light, SCREEN)
            .with_local_lights(self.locals.as_slice())
            .with_water(&self.water_state);
    }

    /// Timestamp when profiling (no timer reads otherwise).
    fn tick(&self) -> u32 {
        if self.profile.is_some() { now_us() } else { 0 }
    }

    /// Add the microseconds since `t0` to one stage.
    fn charge(&mut self, t0: u32, stage: impl Fn(&mut trino_core::perf::StageTimes) -> &mut u32) {
        if let Some(p) = &mut self.profile {
            *stage(&mut p.stages) += now_us().wrapping_sub(t0);
        }
    }

    /// Test hook: print the last presented framebuffer over ISViewer as
    /// `TRINO_FBR:` hex rows — `cargo xtask test n64` turns them into the
    /// emulator golden image (`tests/golden/n64/`).
    pub fn dump_framebuffer(&mut self) {
        unsafe { ffi::trino_debug_fb_dump() }
    }

    pub fn new() -> Self {
        N64Renderer {
            sprites: BTreeMap::new(),
            meshes: BTreeMap::new(),
            fonts: BTreeMap::new(),
            frame_stats: FrameStats::default(),
            last_stats: FrameStats::default(),
            pending_tris: Vec::new(),
            pending_tex: Vec::new(),
            tex_filter: TexFilter::Bilinear,
            order: Vec::new(),
            camera: Camera3::default(),
            tnl_ctx: TnlContext::new(&Camera3::default(), &DEFAULT_LIGHT, SCREEN),
            tnl_scratch: Box::new(TnlScratch::new()),
            light: DEFAULT_LIGHT,
            locals: LightList::EMPTY,
            poses: Vec::new(),
            pose_cache: trino_core::render3d::PoseCache::new(Vec::new()),
            // The Expansion Pak's table when the boot found one (issue #54).
            caps: crate::hw::caps_of_memory(crate::runtime::memory_size()),
            profile: None,
            rsp_meshes: BTreeMap::new(),
            rsp_parts: Vec::new(),
            ranged: false,
            rsp_on: true,
            pending_rsp: Vec::new(),
            rsp_cull: 0,
            rsp_stream: false,
            memo: alloc::vec![MemoSlot::EMPTY; memo_slots()],
            memo_gen: 0,
            rsp_flat: BTreeMap::new(),
            rsp_rigid: BTreeMap::new(),
            rsp_water: BTreeMap::new(),
            pending_water_rsp: Vec::new(),
            water_arena: WaterArena::new(),
            pending_ring_rsp: Vec::new(),
            water_memo: Vec::new(),
            water_bound: [0; 4],
            water_now: None,
            water_frame_no: 0,
            water_cpu_memo: None,
            water_grave: Vec::new(),
            rigid_scratch: None,
            ring_unit: rsp::ring_unit(),
            grave: Vec::new(),
            water_state: WaterState::NONE,
            pending_water: Vec::new(),
            pending_water_tex: Vec::new(),
            shadows: Box::new(ShadowFrame::OFF),
            pending_blobs: Vec::new(),
            pending_shadow: Vec::new(),
            blob_tex: Vec::new(),
            trim: TrimWindow::new(TRIM_FRAMES),
            batch_floor: 0,
            trims: 0,
            pending_add: Vec::new(),
            pending_add_tex: Vec::new(),
            adding: false,
        }
    }

    /// Depth-sort and rasterize the pending model batch (painter's order
    /// across every mesh of the batch). Batches with textured draws are
    /// grouped by texture (stable: depth order within a texture) so TMEM is
    /// loaded once per texture per batch.
    fn flush_model_batch(&mut self) {
        self.flush_cpu_batch();
        if !self.pending_rsp.is_empty() {
            let t0 = self.tick();
            trino_core::zone!("rsp queue");
            self.submit_rsp();
            self.charge(t0, |s| &mut s.submit);
        }
        self.flush_shadows();
        self.flush_water();
        if !self.pending_add.is_empty() {
            self.flush_additive();
        }
        // What follows (2D, the next frame) changes the mode and TMEM.
        self.water_bound = [0; 4];
    }

    /// The batch's shadows, over its opaque surfaces: the blobs (built
    /// here, their texture uploaded once), then the planar ones. In no
    /// particular order: they all blend the same color, which comes out
    /// the same in any order, and never write z.
    fn flush_shadows(&mut self) {
        if !self.pending_blobs.is_empty() {
            self.trim.note(2, self.pending_blobs.len());
            let softness = self.shadows.settings().map_or(0, |s| s.softness);
            let texels = self.blob_texture(softness);
            let mut bound = false;
            let mut out = [EMPTY_TRI; 7];
            for i in 0..self.pending_blobs.len() {
                let t0 = self.tick();
                let b = self.pending_blobs[i];
                let n = match self.shadows.blob(&self.tnl_ctx, b.center, b.radius, b.blob) {
                    Some(q) => sh::blob_tris(&self.tnl_ctx, &self.caps, &q, &mut out),
                    None => 0,
                };
                self.charge(t0, |s| &mut s.tnl);
                if n == 0 {
                    continue;
                }
                let t1 = self.tick();
                if !bound {
                    unsafe {
                        ffi::trino_3d_shadow(texels as *const c_void, BLOB_TEXTURE_SIZE as u32)
                    };
                    bound = true;
                }
                for tri in &out[..n] {
                    emit_tri_tex(tri);
                }
                self.charge(t1, |s| &mut s.submit);
                self.shadows.stats.blobs += 1;
                self.shadows.stats.tris += n as u32;
                self.frame_stats.tris += n as u32;
            }
            self.pending_blobs.clear();
        }
        if !self.pending_shadow.is_empty() {
            self.trim.note(3, self.pending_shadow.len());
            let t0 = self.tick();
            unsafe { ffi::trino_3d_shadow(core::ptr::null(), 0) };
            for tri in &self.pending_shadow {
                emit_tri(tri);
            }
            self.charge(t0, |s| &mut s.submit);
            self.frame_stats.tris += self.pending_shadow.len() as u32;
            self.pending_shadow.clear();
        }
    }

    /// The blob texture for `softness` (`trino_core::shadow::blob_texels`),
    /// made the first time a frame draws it.
    fn blob_texture(&mut self, softness: u8) -> *mut u8 {
        if let Some((_, p)) = self.blob_tex.iter().find(|(s, _)| *s == softness) {
            return *p;
        }
        let mut texels = [0u8; BLOB_TEXTURE_SIZE * BLOB_TEXTURE_SIZE];
        sh::blob_texels(softness, &mut texels);
        let p = unsafe { ffi::trino_alloc_uncached(texels.len() as u32) } as *mut u8;
        if p.is_null() {
            return p;
        }
        // Uncached: the RDP reads what was written, no writeback.
        unsafe { core::ptr::copy_nonoverlapping(texels.as_ptr(), p, texels.len()) };
        self.blob_tex.push((softness, p));
        p
    }

    /// A caster's shadow into the batch: a blob (queued, built at the
    /// flush), or (up to the planar budget, `Caps::max_planar_shadows`) its
    /// mesh flattened onto the receiver by the CPU T&L.
    /// Fill the pose cache for a layered draw (issue #136) before its
    /// shadow, its RSP command or its CPU T&L reads it. Out of line: only
    /// layered draws pay for it.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    fn prepare_pose(&mut self, model: ModelId, params: &ModelParams) {
        if let Some((tmdl, layout)) = self.meshes.get(&model.0) {
            let mesh = Mesh::from_layout(tmdl, layout).with_poses(&self.poses);
            self.pose_cache.prepare_growing(&mesh, params.anim);
        }
    }

    fn cast_shadow(&mut self, model: ModelId, matrix: &Mat34, params: &ModelParams) {
        if self.shadows.tier() == ShadowTier::None {
            return;
        }
        let plan = self.shadows.plan(params.shadow);
        if plan == ShadowPlan::None {
            return;
        }
        let Some((tmdl, layout)) = self.meshes.get(&model.0) else {
            return;
        };
        let sphere = sh::caster_sphere(layout.bounds(), matrix);
        if let ShadowPlan::Blob { radius } = plan {
            self.pending_blobs.push(PendingBlob {
                center: sphere.0,
                radius: sphere.1,
                blob: radius,
            });
            return;
        }
        let t0 = self.tick();
        let mesh = Mesh::from_layout(tmdl, layout)
            .with_poses(&self.poses)
            .with_pose_cache(self.pose_cache.entries());
        let ctx = &self.tnl_ctx;
        if let Some(d) = self.shadows.planar(ctx, sphere.0, matrix, params) {
            let before = self.pending_shadow.len();
            let pending = &mut self.pending_shadow;
            let tnl = sh::planar_tris(
                &self.shadows,
                ctx,
                &mut self.tnl_scratch,
                &self.caps,
                &mesh,
                sphere,
                &d,
                &mut |t| pending.push(t),
            );
            self.frame_stats.tnl.add(&tnl);
            let added = self.pending_shadow.len() - before;
            if added > 0 {
                self.shadows.stats.planar += 1;
                self.shadows.stats.tris += added as u32;
            }
        }
        self.charge(t0, |s| &mut s.tnl);
    }

    /// The batch's water, last: far to near, each surface's texture state
    /// bound once (`trino_3d_water`: blended, z-tested, not written).
    fn flush_water(&mut self) {
        if !self.pending_water_rsp.is_empty() || !self.pending_ring_rsp.is_empty() {
            self.trim.note(5, self.pending_water_rsp.len());
            self.trim.note(6, self.pending_ring_rsp.len());
            let t0 = self.tick();
            trino_core::zone!("water submit");
            for [w, e] in self.pending_water_rsp.iter().chain(&self.pending_ring_rsp) {
                #[cfg(feature = "prof-rsp")]
                if self.profile.is_some() {
                    let bound = &mut self.water_bound;
                    let s = &self.sprites;
                    let work = prof::rsp::work(w);
                    prof::rsp::time(prof::rsp::Ovl::Water, work, || submit_water(s, w, e, bound));
                    continue;
                }
                submit_water(&self.sprites, w, e, &mut self.water_bound);
            }
            self.pending_water_rsp.clear();
            self.pending_ring_rsp.clear();
            self.charge(t0, |s| &mut s.submit);
        }
        if self.pending_water.is_empty() {
            return;
        }
        self.trim.note(4, self.pending_water.len());
        self.frame_stats.tris += self.pending_water.len() as u32;
        let t0 = self.tick();
        self.order.clear();
        for (i, tri) in self.pending_water.iter().enumerate() {
            let group = self.pending_water_tex[i].map_or(0, |t| t.group());
            self.order.push((group, painter_key(tri.depth, i)));
        }
        self.order.sort_unstable();
        self.charge(t0, |s| &mut s.sort);
        let t1 = self.tick();
        let mut bound: Option<Option<TexBind>> = None;
        for &(_, key) in &self.order {
            let i = painter_index(key);
            let tex = self.pending_water_tex[i];
            let sprite = tex.and_then(|t| self.sprites.get(&t.id).map(|e| (e.ptr, t)));
            if bound != Some(tex) {
                let (ptr, dptr, flags, scroll) = match sprite {
                    Some((ptr, t)) => {
                        let detail = t
                            .detail
                            .and_then(|d| self.sprites.get(&d.sprite.0).map(|e| (e.ptr, d)));
                        let flags = ((t.filter == TexFilter::Point) as u32) << 1
                            | detail.map_or(0, |(_, d)| (d.scale_log2 as u32) << 4);
                        let [u, v] = t.water.unwrap_or([0, 0]);
                        (
                            ptr,
                            detail.map_or(core::ptr::null_mut(), |(p, _)| p),
                            flags,
                            (u as u32) << 16 | v as u32,
                        )
                    }
                    None => (core::ptr::null_mut(), core::ptr::null_mut(), 0, 0),
                };
                unsafe { ffi::trino_3d_water(ptr, dptr, flags, scroll) };
                bound = Some(tex);
            }
            if sprite.is_some() {
                emit_tri_tex(&self.pending_water[i]);
            } else {
                emit_tri(&self.pending_water[i]);
            }
        }
        self.charge(t1, |s| &mut s.submit);
        self.pending_water.clear();
        self.pending_water_tex.clear();
    }

    /// The batch's additive triangles (`Blend::Add`), after everything else
    /// in it: grouped by texture (adding commutes, so no depth order), each
    /// texture's mode bound, then the RDP's additive blender over it.
    #[inline(never)]
    fn flush_additive(&mut self) {
        self.frame_stats.tris += self.pending_add.len() as u32;
        self.order.clear();
        for (i, tri) in self.pending_add.iter().enumerate() {
            let group = self.pending_add_tex.get(i).copied().flatten();
            let group = group.map_or(0, |t| t.group());
            self.order.push((group, painter_key(tri.depth, i)));
        }
        self.order.sort_unstable();
        let mut bound: Option<Option<TexBind>> = None;
        for &(_, key) in &self.order {
            let i = painter_index(key);
            let tex = self.pending_add_tex.get(i).copied().flatten();
            let sprite = tex.and_then(|t| self.sprites.get(&t.id).map(|e| (e, t)));
            if bound != Some(tex) {
                match sprite {
                    Some((entry, t)) => {
                        let flags =
                            wrap_flags(t.wrap) | ((t.filter == TexFilter::Point) as u32) << 1;
                        unsafe {
                            ffi::trino_3d_texture_ex(entry.ptr, core::ptr::null_mut(), flags)
                        };
                    }
                    None => unsafe { ffi::trino_3d_begin() },
                }
                unsafe { ffi::trino_3d_additive(1) };
                bound = Some(tex);
            }
            if sprite.is_some() {
                emit_tri_tex(&self.pending_add[i]);
            } else {
                emit_tri(&self.pending_add[i]);
            }
        }
        // The next draw sets its own mode (the opaque one).
        unsafe { ffi::trino_3d_additive(0) };
        self.pending_add.clear();
        self.pending_add_tex.clear();
    }

    /// An additive draw (`Blend::Add`): the CPU T&L draws it like any other
    /// (the RSP never takes one), then its triangles move to the additive
    /// bucket.
    #[inline(never)]
    fn draw_additive(&mut self, model: ModelId, matrix: &Mat34, params: &ModelParams) {
        let before = self.pending_tris.len();
        let rsp = core::mem::replace(&mut self.rsp_on, false);
        self.adding = true;
        self.draw_model_matrix(model, matrix, Material::VertexLit, params);
        self.adding = false;
        self.rsp_on = rsp;
        let at = before.min(self.pending_tris.len());
        for (k, tri) in self.pending_tris.drain(at..).enumerate() {
            self.pending_add.push(tri);
            let tex = self.pending_tex.get(at + k).copied().flatten();
            self.pending_add_tex.push(tex);
        }
        self.pending_tex.truncate(at);
    }

    /// A water draw (`ModelParams::water`): the CPU T&L displaces and
    /// shades it with the frame's ripples, and adds their rings; it goes in
    /// the water bucket.
    fn draw_water(&mut self, model: ModelId, matrix: &Mat34, params: &ModelParams) {
        // The RSP water copy is a whole mesh's: a model with submeshes
        // takes the CPU's water, one submesh at a time.
        let whole = self
            .meshes
            .get(&model.0)
            .is_none_or(|(_, l)| l.submesh_count() == 0);
        if self.rsp_on && whole && self.draw_water_rsp(model, matrix, params) {
            return;
        }
        let Some((tmdl, layout)) = self.meshes.get(&model.0) else {
            return;
        };
        let Some(w) = params.water else {
            return;
        };
        let mesh = Mesh::from_layout(tmdl, layout).with_submesh(params.submesh);
        if params.submesh != 0 && mesh.index_count == 0 {
            return; // a submesh the model does not have
        }
        self.frame_stats.models += 1;
        let texture = mesh
            .texture_for(params)
            .filter(|t| self.sprites.contains_key(&t.0));
        let t0 = self.tick();
        let ctx = &self.tnl_ctx;
        let before = self.pending_water.len();
        let pending = &mut self.pending_water;
        let tnl = trino_core::render3d::tessellate_with(
            &ctx,
            &mut self.tnl_scratch,
            &mesh,
            matrix,
            params,
            &mut |tri| pending.push(tri),
        );
        self.frame_stats.tnl.add(&tnl);
        if let Some(p) = &mut self.profile {
            p.record_model(model, now_us().wrapping_sub(t0), &tnl);
        }
        // Culled whole: the memo answers next frame (same key, margin).
        if let Some(i) = self.water_cpu_memo.take()
            && tnl
                == (TnlStats {
                    culled: 1,
                    ..TnlStats::default()
                })
            && let Some(m) = self.water_memo.get_mut(i)
        {
            m.culled = true;
        }
        let time = self.water_state.time;
        let bind =
            texture.map(|t| TexBind::model(t.0, params, self.tex_filter).with_water(&w, time));
        let added = self.pending_water.len() - before;
        self.pending_water_tex
            .extend(core::iter::repeat_n(bind, added));
    }

    /// Hand every pending RSP command to the overlay, the draws that share a
    /// texture one after another, so TMEM loads it once for them: they are
    /// opaque and z-buffered, so their order doesn't show (the old street's
    /// walk: 21.6 to 10.7 uploads a frame).
    fn submit_rsp(&mut self) {
        trino_core::zone!("rsp submit");
        self.trim.note(1, self.pending_rsp.len());
        #[cfg(feature = "prof-rsp")]
        if self.profile.is_some() {
            return self.submit_rsp_timed();
        }
        let p = &self.pending_rsp;
        // The CPU batch is flushed: its sort keys are free to hold these.
        let order = &mut self.order;
        order.clear();
        let mut i = 0;
        while i < p.len() {
            let f = p[i][0] & (rsp::PALETTE | rsp::TEXTURED | rsp::COLORED);
            let tex = if f & rsp::TEXTURED != 0 {
                p[i + 1][rsp::TEX_BIND]
            } else {
                0
            };
            order.push((tex.into(), u64::from(f) << 32 | i as u64));
            i += if f & rsp::PALETTE != 0 {
                3
            } else if f != 0 {
                2
            } else {
                1
            };
        }
        order.sort_unstable();
        for &(_, key) in order.iter() {
            let (f, i) = ((key >> 32) as u32, key as u32 as usize);
            let w = &p[i];
            if f & rsp::PALETTE != 0 {
                submit_palette(&self.sprites, w, &p[i + 1], &p[i + 2]);
            } else if f & rsp::TEXTURED != 0 {
                submit_textured(&self.sprites, w, &p[i + 1]);
            } else if f & rsp::COLORED != 0 {
                submit_colored(w, &p[i + 1]);
            } else {
                unsafe { ffi::trino_rsp_draw(w.as_ptr()) };
            }
        }
        self.pending_rsp.clear();
    }

    /// [`Self::submit_rsp`] under `--prof rsp` (issue #79): each command
    /// alone on the RSP, timed from its write to the drain after it.
    #[cfg(feature = "prof-rsp")]
    #[inline(never)]
    fn submit_rsp_timed(&mut self) {
        use prof::rsp::{Ovl, time, work};
        let mut i = 0;
        while i < self.pending_rsp.len() {
            let w = &self.pending_rsp[i];
            let p = &self.pending_rsp;
            let ovl = Ovl::of(w[0]);
            let n = match ovl {
                Ovl::Palette => {
                    time(ovl, work(w), || {
                        submit_palette(&self.sprites, w, &p[i + 1], &p[i + 2])
                    });
                    3
                }
                Ovl::Tex => {
                    time(ovl, work(w), || {
                        submit_textured(&self.sprites, w, &p[i + 1])
                    });
                    2
                }
                Ovl::Color => {
                    time(ovl, work(w), || submit_colored(w, &p[i + 1]));
                    2
                }
                _ => {
                    time(ovl, work(w), || unsafe { ffi::trino_rsp_draw(w.as_ptr()) });
                    1
                }
            };
            i += n;
        }
        self.pending_rsp.clear();
    }

    /// The CPU-tessellated part of the batch: sort + submit.
    fn flush_cpu_batch(&mut self) {
        if self.pending_tris.is_empty() {
            return;
        }
        self.trim.note(0, self.pending_tris.len());
        self.frame_stats.tris += self.pending_tris.len() as u32;
        let textured = self.pending_tex.iter().any(Option::is_some);
        let t0 = self.tick();
        let zone = trino_core::trace::Zone::begin("sort");
        // Painter order as 8-byte keys (texture group, depth, submission
        // index) — never move the 88-byte triangles themselves.
        self.order.clear();
        for (i, tri) in self.pending_tris.iter().enumerate() {
            let group = match self.pending_tex.get(i).copied().flatten() {
                Some(t) => t.group(),
                None => 0,
            };
            self.order.push((group, painter_key(tri.depth, i)));
        }
        self.order.sort_unstable();
        self.charge(t0, |s| &mut s.sort);
        zone.end();
        let t1 = self.tick();
        trino_core::zone!("submit");
        let m0 = now_us();
        let (mut binds, mut with_tex) = (0u32, 0u32);
        if !textured {
            unsafe { ffi::trino_3d_begin() }
            for &(_, key) in &self.order {
                emit_tri(&self.pending_tris[painter_index(key)]);
            }
        } else {
            let mut bound: Option<Option<TexBind>> = None;
            for &(_, key) in &self.order {
                let i = painter_index(key);
                let tex = self.pending_tex.get(i).copied().flatten();
                if tex.is_some() {
                    with_tex += 1;
                }
                if bound != Some(tex) {
                    if tex.is_some() {
                        binds += 1;
                    }
                    match tex.and_then(|t| self.sprites.get(&t.id).map(|e| (e, t))) {
                        Some((entry, t)) => {
                            let detail = t
                                .detail
                                .and_then(|d| self.sprites.get(&d.sprite.0).map(|e| (e.ptr, d)));
                            let flags = wrap_flags(t.wrap)
                                | ((t.filter == TexFilter::Point) as u32) << 1
                                | detail.map_or(0, |(_, d)| (d.scale_log2 as u32) << 4);
                            let dptr = detail.map_or(core::ptr::null_mut(), |(p, _)| p);
                            unsafe { ffi::trino_3d_texture_ex(entry.ptr, dptr, flags) };
                        }
                        None => unsafe { ffi::trino_3d_begin() },
                    }
                    bound = Some(tex);
                }
                if tex.is_some_and(|t| self.sprites.contains_key(&t.id)) {
                    emit_tri_tex(&self.pending_tris[i]);
                } else {
                    emit_tri(&self.pending_tris[i]);
                }
            }
        }
        self.charge(t1, |s| &mut s.submit);
        if option_env!("TRINO_WALK_CPU").is_some() {
            let us = now_us().wrapping_sub(m0);
            crate::runtime::log(&alloc::format!(
                "TRINO_FLUSH: tris={} textured={with_tex} binds={binds} sort={} submit={us}\n",
                self.pending_tris.len(),
                m0.wrapping_sub(t0)
            ));
        }
        self.pending_tris.clear();
        self.pending_tex.clear();
    }

    /// One RDP sprite blit (no batch flush).
    fn blit(&mut self, sprite: SpriteId, pos: Vec2, params: &SpriteParams) {
        let Some(entry) = self.sprites.get(&sprite.0) else {
            self.frame_stats.not_loaded += 1;
            return;
        };
        self.frame_stats.sprites += 1;
        let (src_x, src_y, src_w, src_h) = match params.region {
            Some(r) => (
                r.pos.x as i32,
                r.pos.y as i32,
                (r.size.x as i32).max(1),
                (r.size.y as i32).max(1),
            ),
            None => (0, 0, 0, 0),
        };
        let blit = ffi::TrinoBlit {
            x: pos.x,
            y: pos.y,
            scale_x: params.scale.x,
            scale_y: params.scale.y,
            theta: params.rotation,
            flip_x: params.flip_x as u32,
            flip_y: params.flip_y as u32,
            tint: pack_color(params.tint),
            src_x,
            src_y,
            src_w,
            src_h,
        };
        unsafe { ffi::trino_sprite_blit(entry.ptr, &blit) }
    }

    /// Register a `sprite_t` loaded from the DFS under a stable handle.
    pub(crate) fn register(&mut self, id: u32, ptr: *mut c_void) {
        let wh = unsafe { ffi::trino_sprite_size(ptr) };
        let size = [(wh >> 16) as f32, (wh & 0xFFFF) as f32];
        self.sprites.insert(id, SpriteEntry { ptr, size });
    }

    /// Record the texture of the `added` triangles appended at `before`
    /// (the tag list is only materialized once a textured draw joins).
    fn tag_pending(&mut self, before: usize, added: usize, key: Option<TexBind>) {
        if key.is_some() || !self.pending_tex.is_empty() {
            self.pending_tex.resize(before, None);
            self.pending_tex.extend(core::iter::repeat_n(key, added));
        }
    }

    /// RSP overlay self-check: a frame with one fixed triangle drawn by
    /// `rsp_trino.S`, then the pixel at its center (`None` = unreadable).
    pub fn rsp_selftest(&mut self) -> Option<Color> {
        self.begin_frame(Color::BLACK);
        unsafe {
            ffi::trino_3d_begin();
            ffi::trino_rsp_test_tri();
        }
        self.end_frame();
        self.read_pixel(50, 50)
    }

    /// Register a TMDL mesh blob under a stable handle (the asset loader,
    /// or a test building meshes in code). `false` = invalid blob, not
    /// registered.
    pub fn register_mesh(&mut self, id: u32, tmdl: Vec<u8>) -> bool {
        let Ok(layout) = Mesh::from_tmdl(&tmdl).map(|m| m.layout(&tmdl)) else {
            return false;
        };
        let mesh = Mesh::from_layout(&tmdl, &layout);
        // Allocation order matters on the base N64 (GitHub #110: the heap's
        // free block is whole or split by it): the copies are built first,
        // the stale ones dropped after, as they always were.
        if mesh.submesh_count() > 0 {
            // A model with submeshes: an RSP copy of each (its own opacity,
            // texture and vertices), none of the whole, and no rigid or
            // water copy (those draw the whole mesh).
            self.ranged = true;
            self.bury_rsp_copies(id);
            for slot in 1..=mesh.submesh_count() as u8 {
                let part = mesh.with_submesh(slot);
                if rsp_mesh_supported(&part)
                    && let Some(rm) = rsp::build(&part)
                {
                    self.rsp_parts.push((id, slot, rm));
                }
            }
            self.rsp_flat.retain(|k, _| k.0 != id);
            self.rsp_rigid.remove(&id);
            self.rsp_water.remove(&id);
        } else {
            if !self.rsp_parts.is_empty() {
                self.bury_rsp_copies(id); // the id held a model with submeshes
            }
            if rsp_mesh_supported(&mesh)
                && let Some(rm) = rsp::build(&mesh)
            {
                self.rsp_meshes.insert(id, rm);
            }
            self.rsp_flat.retain(|k, _| k.0 != id);
            self.rsp_rigid.remove(&id);
            self.rsp_water.remove(&id);
            // A translucent textured mesh is likely a water surface: its water copy
            // now, not on the first frame that draws it.
            if !mesh.opaque_colors() && rsp_water_mesh_check(&mesh).is_ok() {
                self.rsp_water.insert(id, rsp::build(&mesh));
            }
            if mesh.joint_count() > 0 && rsp_rigid_check(&mesh).is_ok() {
                self.rsp_rigid.insert(id, Rc::new(rigid_copy(&mesh)));
            }
        }
        self.meshes.insert(id, (tmdl, layout));
        self.pose_cache.clear();
        self.memo_gen = self.memo_gen.wrapping_add(1);
        true
    }

    /// See [`N64Renderer::set_rsp_stream`].
    pub fn rsp_stream(&self) -> bool {
        self.rsp_stream
    }

    /// Stream RSP draws as they are issued (when the batch holds no CPU
    /// triangles yet) so the RSP overlaps the CPU's remaining draw calls.
    /// For scenes whose draws are (nearly) all RSP-eligible and that don't
    /// rely on RSP-after-CPU ordering at equal depth.
    pub fn set_rsp_stream(&mut self, on: bool) {
        self.rsp_stream = on;
    }

    /// Send eligible static draws to the RSP T&L overlay (`rsp_trino.S`)
    /// instead of the CPU's `tessellate`.
    /// Whether draws may take the RSP path ([`Self::set_rsp`]).
    pub fn rsp(&self) -> bool {
        self.rsp_on
    }

    pub fn set_rsp(&mut self, on: bool) {
        self.rsp_on = on;
    }

    /// Override the overlay's back-face cull mode (tests).
    pub fn set_rsp_cull(&mut self, cull: u32) {
        self.rsp_cull = cull;
        self.memo_gen = self.memo_gen.wrapping_add(1);
    }

    /// A copy of a registered mesh's TMDL blob (the self-test builds
    /// variants of the game's meshes from it, e.g. with color slots).
    #[cold]
    #[inline(never)]
    pub fn mesh_blob(&self, model: ModelId) -> Option<Vec<u8>> {
        self.meshes.get(&model.0).map(|(b, _)| b.clone())
    }

    /// RSP oracle: draw `model` through the overlay with its screen
    /// vertices copied back, and compare them with the CPU path's
    /// projection and lighting. `Ok` carries the worst differences.
    pub fn rsp_oracle(
        &mut self,
        model: ModelId,
        matrix: &Mat34,
        params: &ModelParams,
    ) -> Result<alloc::string::String, alloc::string::String> {
        // A copy: the frame below needs `self` mutably (a test, not a hot path).
        let Some((tmdl, layout)) = self.meshes.get(&model.0).cloned() else {
            return Err("mesh not registered".into());
        };
        let mesh = Mesh::from_layout(&tmdl, &layout).with_submesh(params.submesh);
        let mv = self.tnl_ctx.projection().0.mul(matrix);
        let Some(d) = rsp_eligible_mv(&self.tnl_ctx, &mesh, matrix, &mv, params) else {
            return Err("draw not RSP-eligible".into());
        };
        // A flat draw: its flat copy, each vertex lit by its face's normal.
        let flat = (params.shading == Shading::Flat).then(|| flat_ratios(matrix));
        let rm = match flat {
            Some(ratios) => {
                let key = (
                    model.0,
                    flat_part(layout.submesh_slot(params.submesh)),
                    ratios,
                );
                bake_flat(&mut self.rsp_flat, key, &mesh);
                self.rsp_flat.get(&key).and_then(Option::as_ref)
            }
            None => self.rsp_copy(model.0, layout.submesh_slot(params.submesh)),
        };
        let Some(rm) = rm else {
            return Err("mesh has no RSP copy".into());
        };
        let seg0 = rm.seg0.clone();
        let n = seg0.len();
        let buf = unsafe { ffi::trino_alloc_uncached((n * 24) as u32) } as *mut u8;
        let phys = unsafe { ffi::trino_phys_addr(buf as *const c_void) };
        let cull = if d.cull_back { self.rsp_cull } else { 2 };
        let words = rsp::draw_words(&self.tnl_ctx, &mv, &d, params.tint, rm, cull, phys);
        let textured = rm.textured;
        let tex = mesh
            .texture_for(params)
            .and_then(|t| self.sprites.get(&t.0).map(|e| (t.0, e.ptr, e.size)));
        if textured && tex.is_none() {
            return Err("texture not loaded".into());
        }
        self.begin_frame(Color::BLACK);
        // The terms always (a white draw's equal its single intensity): no
        // float in an `Option` payload, whose garbage the FPU traps on once
        // LLVM hoists the math out of the branch (see `RspFog`).
        let terms = rsp_color_terms(&self.tnl_ctx, params);
        let palette = rsp_palette(&mesh, params);
        let colored = textured || palette.is_some() || rsp_color(&self.tnl_ctx, params).is_some();
        // A palette (GitHub #122): the palette command of either overlay.
        let table = palette.map(|p| rsp::palette_entry(&p));
        let mut w = words;
        if table.is_some() {
            rsp::mark_palette(&mut w);
        }
        match (tex, &table) {
            (Some((id, ptr, size)), Some(p)) if textured => unsafe {
                let e = rsp::tex_entry(&terms, &mv, size, [0.0, 0.0], [id, 0, 0]);
                w[0] |= rsp::TEXTURED;
                ffi::trino_3d_texture_ex(ptr, core::ptr::null_mut(), 0);
                ffi::trino_rsp_draw_palette(w.as_ptr(), e.as_ptr(), p.as_ptr());
            },
            (_, Some(p)) => unsafe {
                let c = rsp::color_words(&terms, &mv);
                ffi::trino_rsp_draw_palette(w.as_ptr(), c.as_ptr(), p.as_ptr());
            },
            (Some((id, ptr, size)), None) if textured => unsafe {
                let e = rsp::tex_entry(&terms, &mv, size, [0.0, 0.0], [id, 0, 0]);
                ffi::trino_3d_texture_ex(ptr, core::ptr::null_mut(), 0);
                ffi::trino_rsp_draw_textured(words.as_ptr(), e.as_ptr());
            },
            _ if colored => unsafe {
                ffi::trino_rsp_draw_colored(words.as_ptr(), rsp::color_words(&terms, &mv).as_ptr())
            },
            _ => unsafe { ffi::trino_rsp_draw(words.as_ptr()) },
        }
        self.end_frame();
        unsafe { ffi::trino_drain() };
        let (view, focal, screen) = self.tnl_ctx.projection();
        let mv = view.mul(matrix);
        let (cx, cy) = (screen.x * 0.5, screen.y * 0.5);
        let (mut dxy, mut dz, mut dc) = (0i32, 0i32, 0i32);
        // Textured: S, T (1/32 texel) and W, 1/W (relative error, 1/1000).
        let (mut dst, mut dw) = (0i32, 0i32);
        let tex_size = tex.map_or([1.0, 1.0], |t| t.2);
        for (k, &g) in seg0.iter().enumerate() {
            let g = g as usize;
            let rd = |o: usize| unsafe { buf.add(k * 24 + o).read_volatile() };
            let rd16 = |o: usize| i16::from_be_bytes([rd(o), rd(o + 1)]) as i32;
            let p = mv.transform_point(mesh.position(g));
            let ex = ((cx + p.x * focal / p.z) * 4.0) as i32;
            let ey = ((cy - p.y * focal / p.z) * 4.0) as i32;
            let ez = ((1.0 - self.tnl_ctx.near() / p.z) * 32767.0) as i32;
            dxy = dxy.max((rd16(0) - ex).abs()).max((rd16(2) - ey).abs());
            dz = dz.max((rd16(4) - ez).abs());
            let n = match flat {
                Some(ratios) => {
                    let t = core::array::from_fn(|j| mesh.index(3 * (k / 3) + j) as usize);
                    flat_normal(face_normal(&mesh, t), ratios)
                }
                None => mesh.normal(g),
            };
            let lit = n.dot(d.light);
            let lit = if lit > 0.0 { lit } else { 0.0 };
            let (amb, dif, e) = (terms.ambient, terms.diffuse, terms.emissive);
            // The slot's entry first, as the CPU path does: (c p + 127) / 255.
            let c = mesh.color(g);
            let c = match palette {
                Some(p) if mesh.slot(g) > 0 => {
                    let q = p[mesh.slot(g) as usize - 1];
                    let mul = |a: u8, b: u8| ((a as u32 * b as u32 + 127) / 255) as u8;
                    Color::rgba(mul(c.r, q.r), mul(c.g, q.g), mul(c.b, q.b), c.a)
                }
                _ => c,
            };
            let t = params.tint;
            let ch = |v: u8, t: u8, i: usize| {
                let x = v as f32 * (t as f32 / 255.0) * (amb[i] + dif[i] * lit) + e[i] as f32;
                if x > 255.0 { 255.0 } else { x }
            };
            let mut want = [
                ch(c.r, t.r, 0),
                ch(c.g, t.g, 1),
                ch(c.b, t.b, 2),
                c.a as f32 * (t.a as f32 / 255.0),
            ];
            // Fog by view depth after the emissive add (alpha kept).
            let f = terms.fog;
            if f.on {
                let k = ((p.z - f.near) / (f.far - f.near)).clamp(0.0, 1.0);
                for i in 0..3 {
                    want[i] += (f.color[i] as f32 - want[i]) * k;
                }
            }
            for (ch, w) in want.iter().enumerate() {
                dc = dc.max((rd(8 + ch) as i32 - *w as i32).abs());
            }
            // No float from an `Option` payload: LLVM hoists float math out
            // of the branch and the FPU traps on a None's garbage (RspFog).
            if textured {
                let size = tex_size;
                let uv = mesh.uv(g);
                let es = (uv.x * size[0] * 32.0) as i32;
                let et = (uv.y * size[1] * 32.0) as i32;
                dst = dst.max((rd16(12) - es).abs()).max((rd16(14) - et).abs());
                let fx = |o: usize| {
                    let v = u32::from_be_bytes([rd(o), rd(o + 1), rd(o + 2), rd(o + 3)]);
                    v as i32 as f32 / 65536.0
                };
                let rel = |got: f32, want: f32| ((got / want - 1.0).abs() * 1000.0) as i32;
                dw = dw.max(rel(fx(16), p.z)).max(rel(fx(20), 1.0 / p.z));
            }
        }
        let mut msg = alloc::format!("{n} vertices: xy {dxy}/4 px, z {dz}/32767, color {dc}/255");
        if textured {
            msg.push_str(&alloc::format!(", st {dst}/32 texel, w {dw}/1000"));
        }
        if dxy > 2 || dz > 64 || dc > 3 || dst > 2 || dw > 12 {
            Err(msg)
        } else {
            Ok(msg)
        }
    }

    /// Register a font's glyph table (its atlas is the sprite `id`).
    pub(crate) fn register_font(&mut self, id: u32, table: Vec<u8>) {
        if let Ok(font) = BitmapFont::parse(&table) {
            let index = GlyphIndex::build(&font);
            let table = table.into_boxed_slice();
            self.fonts.insert(id, Rc::new(FontEntry { table, index }));
        }
    }

    /// Forget a sprite (its asset group unloaded, issue #56): later draws
    /// of the handle draw nothing (`FrameStats::not_loaded`); its RDRAM is
    /// freed [`GRAVE_FRAMES`] frames on. `false` when it wasn't loaded.
    pub(crate) fn unregister(&mut self, id: u32) -> bool {
        let Some(entry) = self.sprites.remove(&id) else {
            return false;
        };
        // Memoized commands carry the texture's binding.
        self.memo_gen = self.memo_gen.wrapping_add(1);
        self.grave
            .push((self.water_frame_no, Grave::Sprite(entry.ptr)));
        true
    }

    /// The RSP copy of a model's submesh `slot` (0: the whole mesh).
    fn rsp_copy(&self, id: u32, slot: u8) -> Option<&RspMesh> {
        if slot == 0 {
            return self.rsp_meshes.get(&id);
        }
        self.rsp_parts
            .iter()
            .find(|p| p.0 == id && p.1 == slot)
            .map(|p| &p.2)
    }

    /// A model's whole and per-submesh RSP copies to the grave.
    fn bury_rsp_copies(&mut self, id: u32) {
        let now = self.water_frame_no;
        if let Some(m) = self.rsp_meshes.remove(&id) {
            self.grave.push((now, Grave::Rsp(m)));
        }
        let mut i = 0;
        while i < self.rsp_parts.len() {
            if self.rsp_parts[i].0 == id {
                let (_, _, m) = self.rsp_parts.swap_remove(i);
                self.grave.push((now, Grave::Rsp(m)));
            } else {
                i += 1;
            }
        }
    }

    /// Forget a mesh and its RSP copies (flat, rigid, water), freed a few
    /// frames on like [`N64Renderer::unregister`]'s sprites.
    pub fn unregister_mesh(&mut self, id: u32) -> bool {
        let Some(_) = self.meshes.remove(&id) else {
            return false;
        };
        self.pose_cache.clear();
        self.memo_gen = self.memo_gen.wrapping_add(1);
        let now = self.water_frame_no;
        self.bury_rsp_copies(id);
        let flat: Vec<FlatKey> = self
            .rsp_flat
            .keys()
            .filter(|k| k.0 == id)
            .copied()
            .collect();
        for k in flat {
            if let Some(Some(m)) = self.rsp_flat.remove(&k) {
                self.grave.push((now, Grave::Rsp(m)));
            }
        }
        if let Some(rc) = self.rsp_rigid.remove(&id) {
            self.grave.push((now, Grave::Rigid(rc)));
        }
        if let Some(water) = self.rsp_water.remove(&id) {
            // Its remembered water commands point into the copy: they go
            // to the water grave with it.
            for m in self.water_memo.drain(..) {
                if let Some(cmd) = m.cmd {
                    self.water_grave.push((now, cmd));
                }
            }
            if let Some(m) = water {
                self.grave.push((now, Grave::Rsp(m)));
            }
        }
        true
    }

    /// Forget a font's glyph table (its atlas is the sprite of the same
    /// handle).
    pub(crate) fn unregister_font(&mut self, id: u32) -> bool {
        self.fonts.remove(&id).is_some()
    }

    /// Free what waited [`GRAVE_FRAMES`] frames (rigid copies a draw still
    /// holds wait on).
    #[cold]
    fn bury(&mut self) {
        let now = self.water_frame_no;
        let mut keep = Vec::new();
        for (f, g) in self.grave.drain(..) {
            if now.wrapping_sub(f) < GRAVE_FRAMES {
                keep.push((f, g));
            } else if let Err(g) = g.free() {
                keep.push((f, g));
            }
        }
        self.grave = keep;
    }
}

impl Default for N64Renderer {
    fn default() -> Self {
        Self::new()
    }
}

/// One colored RSP command: its 27 words and the entry carrying its color
/// words. Out of line and cold: white-light frames never run it.
#[cold]
#[inline(never)]
fn submit_colored(w: &[u32; rsp::DRAW_WORDS], carrier: &[u32; rsp::DRAW_WORDS]) {
    unsafe { ffi::trino_rsp_draw_colored(w.as_ptr(), carrier.as_ptr()) };
}

/// One textured RSP command: its texture and mode bound by the binding in
/// its carrier entry (`rsp::TEX_BIND`, as `flush_cpu_batch` binds a CPU
/// triangle group), then the command with its color and texture words.
#[cold]
#[inline(never)]
fn submit_textured(
    sprites: &BTreeMap<u32, SpriteEntry>,
    w: &[u32; rsp::DRAW_WORDS],
    carrier: &[u32; rsp::DRAW_WORDS],
) {
    let bind = &carrier[rsp::TEX_BIND..rsp::TEX_BIND + 3];
    let Some(base) = sprites.get(&bind[0]) else {
        return;
    };
    let detail = sprites
        .get(&bind[1])
        .map_or(core::ptr::null_mut(), |e| e.ptr);
    unsafe {
        ffi::trino_3d_texture_ex(base.ptr, detail, bind[2]);
        ffi::trino_rsp_draw_textured(w.as_ptr(), carrier.as_ptr());
    }
}

/// One palette RSP command (GitHub #122): a colored or a textured one (its
/// texture bound first, as [`submit_textured`] does) with the palette
/// table in the entry after its carrier.
#[cold]
#[inline(never)]
fn submit_palette(
    sprites: &BTreeMap<u32, SpriteEntry>,
    w: &[u32; rsp::DRAW_WORDS],
    carrier: &[u32; rsp::DRAW_WORDS],
    palette: &[u32; rsp::DRAW_WORDS],
) {
    if w[0] & rsp::TEXTURED != 0 {
        let bind = &carrier[rsp::TEX_BIND..rsp::TEX_BIND + 3];
        let Some(base) = sprites.get(&bind[0]) else {
            return;
        };
        let detail = sprites
            .get(&bind[1])
            .map_or(core::ptr::null_mut(), |e| e.ptr);
        unsafe { ffi::trino_3d_texture_ex(base.ptr, detail, bind[2]) };
    }
    unsafe { ffi::trino_rsp_draw_palette(w.as_ptr(), carrier.as_ptr(), palette.as_ptr()) };
}

/// A frame's counters on the trace (issue #62): no code at all without the
/// `trace` feature (a constant branch), an out-of-line call with it.
#[inline(always)]
fn trace_counters(stats: &FrameStats) {
    if trino_core::trace::ENABLED {
        trace_counters_out(stats);
    }
}

#[inline(never)]
fn trace_counters_out(stats: &FrameStats) {
    trino_core::trace::counter("draws", stats.models);
    trino_core::trace::counter("tris", stats.tris);
    trino_core::trace::counter("rsp_draws", stats.tnl.rsp_draws);
    trino_core::trace::counter("rsp_tris", stats.tnl.rsp_tris);
}

/// Microseconds the profiled frames waited for the RSP and RDP at
/// `end_frame` (`trino_drain`), since the last [`take_drain_us`]. A static,
/// not a renderer or profile field: growing those structs moved hot data
/// and slowed every RSP draw (measured in ares, 2026-10-16).
static DRAIN_US: AtomicU32 = AtomicU32::new(0);

/// [`DRAIN_US`], reset.
pub fn take_drain_us() -> u32 {
    let d = DRAIN_US.load(Ordering::Relaxed);
    DRAIN_US.store(0, Ordering::Relaxed);
    d
}

/// Gouraud triangle (vertex colors only).
/// A memoized draw whose sphere left the band: are its vertices still
/// inside ([`rsp_hull_inside`])? Out of line: it's off the hot path.
#[inline(never)]
/// A draw's model translation under the view's rotation, as float bits:
/// what [`RspPan::new`] stores as `s`, by the same arithmetic, so a memo
/// hit tells an unmoved draw bit for bit (the placed key holds only the
/// translation's cell, GitHub #139).
#[inline(always)]
fn placed_bits(v: &[[f32; 4]; 3], matrix: &Mat34) -> [u32; 3] {
    let m = &matrix.m;
    core::array::from_fn(|i| (v[i][0] * m[0][3] + v[i][1] * m[1][3] + v[i][2] * m[2][3]).to_bits())
}

/// Queue a command copied from `words` (a memo entry's): one copy, where
/// a `push` of an array built from the slice first zeroes the array and
/// copies twice (newlib `memset` + `memcpy` per memo hit, GitHub #139).
#[inline(always)]
fn push_words(pending: &mut Vec<[u32; rsp::DRAW_WORDS]>, words: &[u32]) {
    debug_assert_eq!(words.len(), rsp::DRAW_WORDS);
    pending.reserve(1);
    let n = pending.len();
    // SAFETY: room for one more reserved above; `words` holds exactly
    // DRAW_WORDS initialized words, written whole before the length moves.
    unsafe {
        let dst = pending.as_mut_ptr().add(n) as *mut u32;
        core::ptr::copy_nonoverlapping(words.as_ptr(), dst, rsp::DRAW_WORDS);
        pending.set_len(n + 1);
    }
}

fn hull_inside(
    ctx: &TnlContext,
    meshes: &BTreeMap<u32, (Vec<u8>, MeshLayout)>,
    model: ModelId,
    matrix: &Mat34,
) -> bool {
    meshes.get(&model.0).is_some_and(|(tmdl, layout)| {
        let mesh = Mesh::from_layout(tmdl, layout);
        rsp_hull_inside(ctx, &mesh, &ctx.projection().0.mul(matrix))
    })
}

fn emit_tri(tri: &ScreenTri) {
    let pts = [
        tri.pts[0].x,
        tri.pts[0].y,
        tri.pts[1].x,
        tri.pts[1].y,
        tri.pts[2].x,
        tri.pts[2].y,
    ];
    let mut colors = [0u8; 12];
    for (i, c) in tri.colors.iter().enumerate() {
        colors[i * 4..i * 4 + 4].copy_from_slice(&[c.r, c.g, c.b, c.a]);
    }
    unsafe { ffi::trino_tri(pts.as_ptr(), colors.as_ptr(), tri.z.as_ptr()) }
}

/// Textured + gouraud triangle (texture bound by `trino_3d_texture`).
fn emit_tri_tex(tri: &ScreenTri) {
    let mut v = [0f32; 30];
    for i in 0..3 {
        let c = tri.colors[i];
        v[i * 10..i * 10 + 10].copy_from_slice(&[
            tri.pts[i].x,
            tri.pts[i].y,
            tri.z[i],
            tri.uv[i].x,
            tri.uv[i].y,
            tri.w[i],
            c.r as f32 / 255.0,
            c.g as f32 / 255.0,
            c.b as f32 / 255.0,
            c.a as f32 / 255.0,
        ]);
    }
    unsafe { ffi::trino_tri_tex(v.as_ptr()) }
}

/// `trino_3d_texture_ex`'s addressing bits: bit 0 clamps and cuts at half
/// alpha (billboards), bit 2 only clamps.
fn wrap_flags(w: TexWrap) -> u32 {
    (w == TexWrap::Cutout) as u32 | ((w == TexWrap::Clamp) as u32) << 2
}

/// The texels a draw's scroll has moved its texture at `time`. Out of line
/// and small: every textured draw's code passes here, few of them scroll,
/// and what the image grows by is the heap's (GitHub #186).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
fn scroll_texels(params: &ModelParams, time: f32, size: [f32; 2]) -> [f32; 2] {
    let [u, v] = uv_shift(params.uv_scroll.offset(time));
    [u * size[0], v * size[1]]
}

impl N64Renderer {
    /// Queue one RSP draw command. Streaming: hand the overlay a chunk as
    /// soon as it is full (and the batch holds no CPU triangles), so the
    /// RSP starts while the CPU is still issuing draws. Single-draw
    /// streaming hung the RDP in ares under heavy 2D traffic (see the
    /// n64-performance skill); chunks keep the proven burst pattern.
    fn queue_rsp(&mut self, words: [u32; rsp::DRAW_WORDS]) {
        self.pending_rsp.push(words);
        self.stream_rsp();
    }

    /// [`Self::queue_rsp`]'s streaming: a full chunk goes to the overlay.
    fn stream_rsp(&mut self) {
        if self.rsp_stream
            && self.pending_tris.is_empty()
            && self.pending_rsp.len() >= RSP_STREAM_CHUNK
        {
            self.submit_rsp();
            unsafe { ffi::trino_rsp_flush() };
        }
    }

    /// A model with submeshes drawn whole (ADR 0059): one batch per submesh,
    /// each with its own baked texture, RSP copy and bounds; its shadow is
    /// the whole model's, cast once. `false`: the model has none, so the
    /// draw is the common one. Out of line: only such models pay for it.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    fn draw_ranges(
        &mut self,
        model: ModelId,
        matrix: &Mat34,
        material: Material,
        params: &ModelParams,
    ) -> bool {
        let n = match self.meshes.get(&model.0) {
            Some((_, l)) if l.submesh_count() > 0 => l.submesh_count(),
            _ => return false,
        };
        if params.anim.is_some_and(|a| a.pose != 0) {
            self.prepare_pose(model, params);
        }
        if params.shadow.casts() {
            self.cast_shadow(model, matrix, params);
        }
        let each = ModelParams {
            shadow: trino_core::shadow::ShadowCast::None,
            ..*params
        };
        for i in 0..n {
            self.draw_model_matrix(model, matrix, material, &each.only_submesh(i));
        }
        true
    }

    /// The part of [`Renderer::draw_model_matrix`] before the memo for the
    /// draws that need it: water, an animation pose, a shadow, a rigid
    /// skeleton. `true` when the draw is done.
    #[inline(never)]
    fn draw_model_special(&mut self, model: ModelId, matrix: &Mat34, params: &ModelParams) -> bool {
        if params.water.is_some() {
            self.draw_water(model, matrix, params);
            return true;
        }
        if params.blend == Blend::Add && !self.adding {
            self.draw_additive(model, matrix, params);
            return true;
        }
        if params.anim.is_some_and(|a| a.pose != 0) {
            self.prepare_pose(model, params);
        }
        if params.shadow.casts() {
            self.cast_shadow(model, matrix, params);
        }
        // A rigid skinned mesh: a command per joint on screen, when every
        // part qualifies.
        if self.rsp_on
            && let Some(rc) = self.rsp_rigid.get(&model.0).cloned()
        {
            return self.draw_rigid(model, matrix, params, &rc);
        }
        false
    }

    /// A draw the memo didn't answer: the eligibility test and a new RSP
    /// command (remembered), or the CPU T&L.
    #[inline(never)]
    fn draw_model_miss(
        &mut self,
        model: ModelId,
        matrix: &Mat34,
        params: &ModelParams,
        key: Option<MemoKey>,
    ) {
        if trino_core::trace::ENABLED && key.is_some() {
            prof::bump(prof::Counter::MemoMiss);
        }
        let Some((tmdl, layout)) = self.meshes.get(&model.0) else {
            // Unknown or unloaded (its group is not ready): counted.
            self.frame_stats.not_loaded += 1;
            return;
        };
        let slot = layout.submesh_slot(params.submesh);
        let mesh = Mesh::from_layout(tmdl, layout)
            .with_submesh(params.submesh)
            .with_poses(&self.poses)
            .with_pose_cache(self.pose_cache.entries());
        if params.submesh != 0 && mesh.index_count == 0 {
            return; // a submesh the model does not have
        }
        self.frame_stats.models += 1;
        // `view · model` once: the eligibility test and the command share it.
        let eligible_zone = trino_core::trace::Zone::begin("eligible");
        let rsp = match self.rsp_copy(model.0, slot) {
            Some(rm) if self.rsp_on => {
                let mv = self.tnl_ctx.projection().0.mul(matrix);
                let d = rsp_eligible_mv(&self.tnl_ctx, &mesh, matrix, &mv, params);
                if trino_core::trace::ENABLED && d.is_none() {
                    prof::bump(prof::Counter::RspReject);
                }
                d.map(|d| (rm, d, mv))
            }
            _ => None,
        };
        eligible_zone.end();
        // A flat draw goes out with the mesh's flat copy (face normals).
        let rsp = match rsp {
            Some((_, d, mv)) if params.shading == Shading::Flat => {
                let key = (model.0, flat_part(slot), flat_ratios(matrix));
                bake_flat(&mut self.rsp_flat, key, &mesh);
                let rm = self.rsp_flat.get(&key).and_then(Option::as_ref);
                rm.map(|rm| (rm, d, mv))
            }
            r => r,
        };
        // A textured copy needs its texture loaded: without it the CPU path
        // draws the mesh untextured.
        let tex = match &rsp {
            Some((rm, ..)) if rm.textured => mesh
                .texture_for(params)
                .and_then(|t| self.sprites.get(&t.0).map(|e| (t.0, e.size))),
            _ => None,
        };
        let rsp = rsp.filter(|(rm, ..)| !rm.textured || tex.is_some());
        if let Some((rm, d, mv)) = rsp {
            // The overlay transforms, lights and rasterizes the whole draw;
            // the command goes out with the batch (flush_model_batch).
            trino_core::zone!("rsp cmd");
            let t0 = self.tick();
            let cull = if d.cull_back { self.rsp_cull } else { 2 };
            let words = rsp::draw_words(&self.tnl_ctx, &mv, &d, params.tint, rm, cull, 0);
            let tris = (mesh.index_count / 3) as u32;
            // Textured (44 words, never remembered): the texture's binding,
            // color and texture words ride in the next entry.
            if let Some((id, size)) = tex {
                let b = TexBind::model(id, params, self.tex_filter);
                let detail = b.detail.filter(|d| self.sprites.contains_key(&d.sprite.0));
                let flags = wrap_flags(b.wrap)
                    | ((b.filter == TexFilter::Point) as u32) << 1
                    | detail.map_or(0, |d| (d.scale_log2 as u32) << 4);
                let bind = [id, detail.map_or(0, |d| d.sprite.0), flags];
                let c = rsp_color_terms(&self.tnl_ctx, params);
                let shift = scroll_texels(params, self.water_state.time, size);
                let entry = rsp::tex_entry(&c, &mv, size, shift, bind);
                let mut words = words;
                words[0] |= rsp::TEXTURED;
                // Recolored slots (never remembered: `MemoKey` refuses a
                // palette): the table rides in a third entry.
                if let Some(p) = rsp_palette(&mesh, params) {
                    rsp::mark_palette(&mut words);
                    self.pending_rsp.push(words);
                    self.pending_rsp.push(entry);
                    self.queue_rsp(rsp::palette_entry(&p));
                    self.count_rsp(model, t0, tris);
                    return;
                }
                if let Some(k) = key {
                    let mut e = [0u32; MEMO_ENTRY];
                    e.copy_from_slice(&entry[..MEMO_ENTRY]);
                    remember(
                        &mut self.memo,
                        &self.tnl_ctx,
                        k,
                        &words,
                        &e,
                        &mv,
                        &mesh,
                        matrix,
                        tris,
                        self.water_frame_no,
                    );
                }
                self.pending_rsp.push(words);
                self.queue_rsp(entry);
                self.count_rsp(model, t0, tris);
                return;
            }
            // A palette (GitHub #122): the colored overlay's palette
            // command, whatever the light, its color words and then its
            // table in the next two entries (never remembered).
            if let Some(p) = rsp_palette(&mesh, params) {
                let c = rsp_color_terms(&self.tnl_ctx, params);
                let mut words = words;
                words[0] |= rsp::COLORED;
                rsp::mark_palette(&mut words);
                self.pending_rsp.push(words);
                self.pending_rsp.push(rsp::color_entry(&c, &mv));
                self.queue_rsp(rsp::palette_entry(&p));
                self.count_rsp(model, t0, tris);
                return;
            }
            // The colored command (40 words): its color words ride in the
            // next queue entry, queued together, never split by a streamed
            // chunk.
            let color = rsp_color(&self.tnl_ctx, params).map(|c| rsp::color_entry(&c, &mv));
            let mut words = words;
            if color.is_some() {
                words[0] |= rsp::COLORED;
            }
            if let Some(k) = key {
                let mut e = [0u32; MEMO_ENTRY];
                if let Some(c) = &color {
                    e[..rsp::COLOR_WORDS].copy_from_slice(&c[..rsp::COLOR_WORDS]);
                }
                remember(
                    &mut self.memo,
                    &self.tnl_ctx,
                    k,
                    &words,
                    &e,
                    &mv,
                    &mesh,
                    matrix,
                    tris,
                    self.water_frame_no,
                );
            }
            match color {
                Some(c) => {
                    self.pending_rsp.push(words);
                    self.queue_rsp(c);
                }
                None => self.queue_rsp(words),
            }
            self.count_rsp(model, t0, tris);
            return;
        }
        let texture = mesh
            .texture_for(params)
            .filter(|t| self.sprites.contains_key(&t.0));
        let before = self.pending_tris.len();
        let t0 = self.tick();
        let pending = &mut self.pending_tris;
        let tnl_zone = trino_core::trace::Zone::begin("cpu tnl");
        let tnl = trino_core::render3d::tessellate_with(
            &self.tnl_ctx,
            &mut self.tnl_scratch,
            &mesh,
            matrix,
            params,
            &mut |tri| pending.push(tri),
        );
        tnl_zone.end();
        if option_env!("TRINO_WALK_CPU").is_some() {
            let us = now_us().wrapping_sub(t0);
            let why = match self.rsp_copy(model.0, slot) {
                None => trino_core::render3d::rsp_mesh_check(&mesh).err(),
                Some(_) => {
                    let mv = self.tnl_ctx.projection().0.mul(matrix);
                    trino_core::render3d::rsp_check_mv(&self.tnl_ctx, &mesh, matrix, &mv, params).err()
                }
            };
            crate::runtime::log(&alloc::format!(
                "TRINO_CPU: {:08x} sub={} why={why:?} tex={} in={} out={} back={} split={} clip={} culled={} verts={} us={us}\n",
                model.0, params.submesh, texture.is_some() as u8, tnl.tris_in, tnl.emitted,
                tnl.backfaced, tnl.splits, tnl.clipped, tnl.culled, tnl.verts
            ));
        }
        if !params.uv_scroll.is_none() || params.flags.decal() {
            let offset = params.uv_scroll.offset(self.water_state.time);
            place(&self.caps, params, offset, &mut self.pending_tris[before..]);
        }
        self.frame_stats.tnl.add(&tnl);
        if let Some(p) = &mut self.profile {
            p.record_model(model, now_us().wrapping_sub(t0), &tnl);
        }
        // Culled whole (a tile behind the camera): the memo answers while the
        // camera stays put.
        if let Some(k) = key
            && tnl
                == (TnlStats {
                    culled: 1,
                    ..TnlStats::default()
                })
        {
            let v = &self.tnl_ctx.projection().0.m;
            let mut entry = [0u32; MEMO_WORDS];
            entry[0] = MEMO_CULLED;
            // Where it was culled (the hit compares it: a moved draw
            // takes the full path again).
            entry[rsp::DRAW_WORDS..rsp::DRAW_WORDS + 3].copy_from_slice(&placed_bits(v, matrix));
            entry[MEMO_T] = v[0][3].to_bits();
            entry[MEMO_T + 1] = v[1][3].to_bits();
            entry[MEMO_T + 2] = v[2][3].to_bits();
            prof::note_store(&self.memo, &k);
            memo::store_at(&mut self.memo, k, entry, 0, self.water_frame_no);
        }
        let added = self.pending_tris.len() - before;
        let filter = self.tex_filter;
        self.tag_pending(
            before,
            added,
            texture.map(|t| TexBind::model(t.0, params, filter)),
        );
    }

    /// Statistics and profile of one RSP draw of `tris` triangles.
    #[inline]
    fn count_rsp(&mut self, model: ModelId, t0: u32, tris: u32) {
        // Two counters, not a `TnlStats` sum (GitHub #139: every RSP draw
        // added two 14-field structs).
        self.frame_stats.tnl.rsp_draws += 1;
        self.frame_stats.tnl.rsp_tris += tris;
        if self.profile.is_some() {
            self.profile_rsp(model, t0, tris);
        }
    }

    /// [`Self::count_rsp`]'s profile (measured frames only).
    #[inline(never)]
    fn profile_rsp(&mut self, model: ModelId, t0: u32, tris: u32) {
        if let Some(p) = &mut self.profile {
            p.record_rsp(model, now_us().wrapping_sub(t0), tris);
        }
    }

    /// [`Self::count_rsp`] plus the CPU work `cpu` the draw also did (a
    /// water draw's ring decals).
    fn count_rsp_with(&mut self, model: ModelId, t0: u32, tris: u32, cpu: &TnlStats) {
        let mut tnl = TnlStats {
            rsp_draws: 1,
            rsp_tris: tris,
            ..TnlStats::default()
        };
        tnl.add(cpu);
        self.frame_stats.tnl.add(&tnl);
        if let Some(p) = &mut self.profile {
            p.record_model(model, now_us().wrapping_sub(t0), &tnl);
        }
    }
}

/// Glyphs per `trino_text_run` call (a stack buffer of 3 words each).
const TEXT_RUN: usize = 32;

/// A registered font: its glyph table and the direct index of its
/// codepoints below 256 (built once, at register).
struct FontEntry {
    table: alloc::boxed::Box<[u8]>,
    index: GlyphIndex,
}

impl FontEntry {
    fn font(&self) -> Option<BitmapFont<'_>> {
        BitmapFont::parse(&self.table)
            .ok()
            .map(|f| f.with_index(&self.index))
    }
}

/// Draws per streamed RSP chunk ([`N64Renderer::set_rsp_stream`]).
const RSP_STREAM_CHUNK: usize = 8;

fn pack_color(c: Color) -> u32 {
    ((c.r as u32) << 24) | ((c.g as u32) << 16) | ((c.b as u32) << 8) | c.a as u32
}

impl Renderer for N64Renderer {
    /// One shared copy of the provided loop (ADR 0059): the default method
    /// would be built again in every codegen unit that draws a scene.
    #[inline(never)]
    fn draw_model_submeshes(
        &mut self,
        model: ModelId,
        matrix: &Mat34,
        material: Material,
        params: &ModelParams,
        surfaces: &[trino_core::SubmeshSurface],
    ) {
        if surfaces.is_empty() {
            self.draw_model_matrix(model, matrix, material, params);
            return;
        }
        for (i, s) in surfaces.iter().enumerate() {
            let mut p = s.over(params).only_submesh(i);
            if i > 0 {
                p.shadow = trino_core::shadow::ShadowCast::None;
            }
            self.draw_model_matrix(model, matrix, material, &p);
        }
    }

    fn caps(&self) -> &Caps {
        &self.caps
    }

    fn begin_frame(&mut self, clear: Color) {
        self.frame_stats = FrameStats::default();
        self.shadows.clear();
        self.pending_blobs.clear();
        self.pending_shadow.clear();
        self.water_state = WaterState::NONE;
        self.tnl_ctx = self.tnl_ctx.with_water(&self.water_state);
        self.water_arena.next_frame();
        self.water_frame_no = self.water_frame_no.wrapping_add(1);
        if !self.water_grave.is_empty() {
            let now = self.water_frame_no;
            self.water_grave.retain(|(f, _)| now.wrapping_sub(*f) < 4);
        }
        if !self.grave.is_empty() {
            self.bury();
        }
        self.poses.clear();
        self.pose_cache.begin_frame();
        if self.locals.set(&[], 0) {
            self.rebuild_tnl();
        }
        trino_core::trace::frame_mark(self.water_frame_no);
        let t0 = self.tick();
        let zone = trino_core::trace::Zone::begin("begin");
        unsafe { ffi::trino_frame_begin(pack_color(clear)) }
        zone.end();
        self.charge(t0, |s| &mut s.begin);
        if let Some(p) = &mut self.profile {
            p.frames += 1;
        }
    }

    fn draw_sprite(&mut self, sprite: SpriteId, pos: Vec2, params: &SpriteParams) {
        self.flush_model_batch();
        trino_core::zone!("2d");
        let t0 = self.tick();
        self.blit(sprite, pos, params);
        self.charge(t0, |s| &mut s.sprites);
    }

    fn camera_eye(&self) -> Option<trino_core::Vec3> {
        Some(self.camera.eye)
    }

    fn lod_view(&self) -> f32 {
        trino_core::scene::lod_view_of(self.tnl_ctx.focal())
    }

    fn set_camera(&mut self, camera: &Camera3) {
        self.flush_model_batch();
        // The same camera every frame (most frames of most games) keeps
        // the T&L constants and the memo.
        if *camera != self.camera {
            let before = self.tnl_ctx.projection();
            let near = self.tnl_ctx.near();
            self.camera = *camera;
            self.rebuild_tnl();
            // Only the view's translation moved (a pan): remembered
            // commands are patched, not dropped.
            let after = self.tnl_ctx.projection();
            let turned = (0..3).any(|r| (0..3).any(|c| before.0.m[r][c] != after.0.m[r][c]))
                || before.1 != after.1
                || near != self.tnl_ctx.near();
            if turned {
                self.memo_gen = self.memo_gen.wrapping_add(1);
            }
        }
    }

    fn set_light(&mut self, light: &Light) {
        // Lighting is resolved into vertex colors at tessellation time, so
        // a change needs no batch flush.
        if *light != self.light {
            self.light = *light;
            self.rebuild_tnl();
            self.memo_gen = self.memo_gen.wrapping_add(1);
        }
    }

    fn set_texture_filter(&mut self, filter: TexFilter) {
        let f = match filter {
            TexFilter::Default => TexFilter::Bilinear,
            f => f,
        };
        // Remembered textured commands carry the old default's binding.
        if f != self.tex_filter {
            self.tex_filter = f;
            self.memo_gen = self.memo_gen.wrapping_add(1);
        }
    }

    #[cfg_attr(target_os = "none", optimize(size))]
    fn push_pose(&mut self, pose: &trino_core::anim::AnimPose) -> trino_core::AnimRef {
        let (a, entry) = pose.table_entry(self.caps.anim_layers, self.poses.len());
        if let Some(e) = entry {
            self.poses.push(e);
        }
        a
    }

    #[cfg_attr(target_os = "none", optimize(size))]
    fn pose_joints(&self, model: ModelId, anim: &trino_core::AnimRef, out: &mut [Mat34]) -> usize {
        let Some((tmdl, layout)) = self.meshes.get(&model.0) else {
            return 0;
        };
        Mesh::from_layout(tmdl, layout)
            .with_poses(&self.poses)
            .with_pose_cache(self.pose_cache.entries())
            .pose_world(Some(*anim), out)
    }

    #[cfg_attr(target_os = "none", optimize(size))]
    fn inspect_model(&self, model: ModelId, f: &mut dyn FnMut(&Mesh<'_>)) -> bool {
        let Some((tmdl, layout)) = self.meshes.get(&model.0) else {
            return false;
        };
        f(&Mesh::from_layout(tmdl, layout).with_markers(tmdl));
        true
    }

    fn set_local_lights(&mut self, lights: &[LocalLight]) {
        // Per vertex, no flush. The memo needs no new generation: a
        // remembered command is an RSP draw no light reached, and a hit
        // tests the lights again (`draw_model_matrix`).
        if self.locals.set(lights, self.caps.max_local_lights) {
            self.rebuild_tnl();
        }
    }

    // Queued blobs are built at the flush, under the settings and
    // receivers they were drawn with: a change mid-batch flushes first.
    fn set_shadows(&mut self, settings: Option<&ShadowSettings>) {
        if !self.pending_blobs.is_empty() {
            self.flush_model_batch();
        }
        self.shadows.set(settings, &self.caps, ShadowTier::Map);
    }

    fn set_shadow_receivers(&mut self, planes: &[ShadowPlane]) {
        if !self.pending_blobs.is_empty() {
            self.flush_model_batch();
        }
        self.shadows.set_receivers(planes);
    }

    fn set_water(&mut self, time: f32, ripples: &[Ripple]) {
        self.water_state = WaterState::new(time, ripples, self.caps.max_ripples);
        // The context carries it: water draws read it from there (a copy of
        // the context per draw was most of a water draw's CPU time).
        self.tnl_ctx = self.tnl_ctx.with_water(&self.water_state);
    }

    fn draw_model(
        &mut self,
        model: ModelId,
        transform: &Transform3,
        material: Material,
        params: &ModelParams,
    ) {
        self.draw_model_matrix(model, &transform.matrix(), material, params);
    }

    fn draw_model_matrix(
        &mut self,
        model: ModelId,
        matrix: &Mat34,
        material: Material,
        params: &ModelParams,
    ) {
        trino_core::zone!("draw");
        // A model with submeshes drawn whole: one draw per submesh.
        if self.ranged && params.submesh == 0 && self.draw_ranges(model, matrix, material, params) {
            return;
        }
        // Water, poses, shadows and skeletons: out of the common draw's
        // way (GitHub #139: this function is every RSP draw's hot path,
        // and its size is I-cache the game's own loop needs).
        if params.water.is_some()
            || params.anim.is_some()
            || params.shadow.casts()
            || params.blend != Blend::Alpha
            || (self.rsp_on && !self.rsp_rigid.is_empty())
        {
            if self.draw_model_special(model, matrix, params) {
                return;
            }
        }
        // A draw that repeats under the same camera and light: last
        // frame's command.
        let key = if self.rsp_on {
            MemoKey::placed(model.0, self.memo_gen, matrix, params)
        } else {
            None
        };
        let memo_zone = trino_core::trace::Zone::begin("memo");
        let now = self.water_frame_no;
        if let Some(k) = &key
            && let Some(hit) = memo::find_mut(&mut self.memo, k)
        {
            memo::touch(hit, now);
            let v = &self.tnl_ctx.projection().0.m;
            let t = [v[0][3].to_bits(), v[1][3].to_bits(), v[2][3].to_bits()];
            // The draw's translation under the view's rotation (the key
            // holds only its cell; the generation, the rotation): the
            // very arithmetic `RspPan::new` stored, so an unmoved draw
            // compares equal bit for bit.
            let sb = placed_bits(v, matrix);
            let s = sb.map(f32::from_bits);
            let w = &mut hit.words;
            let placed = w[rsp::DRAW_WORDS..rsp::DRAW_WORDS + 3] == sb;
            let still = placed && w[MEMO_T..MEMO_T + 3] == t;
            if w[0] == MEMO_CULLED {
                // Culled whole under this very camera last time: culled
                // again. Moved: the full path decides.
                if still {
                    let culled = TnlStats {
                        culled: 1,
                        ..TnlStats::default()
                    };
                    self.frame_stats.models += 1;
                    self.frame_stats.tnl.add(&culled);
                    if let Some(p) = &mut self.profile {
                        p.record_model(model, 0, &culled);
                    }
                    prof::bump(prof::Counter::MemoCulled);
                    return;
                }
            } else {
                let f = |w: &[u32; MEMO_WORDS], i: usize| f32::from_bits(w[rsp::DRAW_WORDS + i]);
                let pan = RspPan {
                    s,
                    q: [f(w, 3), f(w, 4), f(w, 5)],
                    r2: f(w, 6),
                };
                let mt = pan.translation([v[0][3], v[1][3], v[2][3]]);
                // A local light reaching it now: the CPU T&L lights it.
                let lit = !self.locals.is_empty()
                    && params.shading != Shading::Unlit
                    && self.tnl_ctx.lights_touch(pan.center(mt), pan.r2);
                // Moved (a pan, or the draw itself): still inside the band
                // where it is now (its sphere, or else its vertices: a
                // ground tile whose sphere crosses the band)? Else the draw
                // takes the full path (maybe the CPU's). A colored command
                // (fog, a colored light) is reused only unmoved: its fog
                // row follows the view, and a move may take it into the fog
                // band where its edges need splits.
                let colored = w[0] & (rsp::COLORED | rsp::TEXTURED) != 0;
                if !lit
                    && (still
                        || (!colored
                            && (rsp_band(&self.tnl_ctx, pan.center(mt), pan.r2)
                                || hull_inside(&self.tnl_ctx, &self.meshes, model, matrix))))
                {
                    let t0 = if self.profile.is_some() { now_us() } else { 0 };
                    if !still {
                        let mut c = [0u32; rsp::DRAW_WORDS];
                        c.copy_from_slice(&w[..rsp::DRAW_WORDS]);
                        rsp::patch_translation(&self.tnl_ctx, &mut c, mt);
                        w[..rsp::DRAW_WORDS].copy_from_slice(&c);
                        w[rsp::DRAW_WORDS..rsp::DRAW_WORDS + 3].copy_from_slice(&sb);
                        w[MEMO_T..MEMO_T + 3].copy_from_slice(&t);
                        prof::bump(prof::Counter::MemoMoved);
                    }
                    // Straight from the memo into the queue (no copies on
                    // the way: each costs a hit as much as the rest of it).
                    let entry = if w[0] & rsp::TEXTURED != 0 {
                        MEMO_ENTRY
                    } else if colored {
                        rsp::COLOR_WORDS
                    } else {
                        0
                    };
                    let pending = &mut self.pending_rsp;
                    push_words(pending, &w[..rsp::DRAW_WORDS]);
                    if entry > 0 {
                        let mut e = [0u32; rsp::DRAW_WORDS];
                        e[..entry].copy_from_slice(&w[MEMO_COLOR..MEMO_COLOR + entry]);
                        pending.push(e);
                    }
                    let tris = hit.extra;
                    self.frame_stats.models += 1;
                    self.stream_rsp();
                    self.count_rsp(model, t0, tris);
                    prof::bump(prof::Counter::MemoHit);
                    return;
                }
            }
        }
        memo_zone.end();
        self.draw_model_miss(model, matrix, params, key);
    }
    fn draw_billboard(&mut self, sprite: SpriteId, pos: Vec3, params: &BillboardParams) {
        let Some(entry) = self.sprites.get(&sprite.0) else {
            self.frame_stats.not_loaded += 1;
            return;
        };
        let size = unsafe { ffi::trino_sprite_size(entry.ptr) };
        let (w, h) = ((size >> 16) as f32, (size & 0xFFFF) as f32);
        let uv = trino_core::render3d::region_uv(params.region, w, h);
        let Some(tris) = trino_core::render3d::billboard_with(&self.tnl_ctx, pos, params, uv)
        else {
            return;
        };
        self.frame_stats.sprites += 1;
        let before = self.pending_tris.len();
        self.pending_tris.extend_from_slice(&tris);
        self.tag_pending(
            before,
            2,
            Some(TexBind::billboard(sprite.0, self.tex_filter)),
        );
    }

    fn end_frame(&mut self) {
        self.flush_model_batch();
        if let Some(peaks) = self.trim.end_frame() {
            self.trim_to(peaks);
        }
        self.frame_stats.shadows = self.shadows.stats;
        self.last_stats = self.frame_stats;
        trace_counters(&self.frame_stats);
        prof::end_frame();
        let t0 = self.tick();
        trino_core::zone!("end");
        unsafe { ffi::trino_frame_end() }
        // Profiling: charge the RSP/RDP work this frame queued to the frame
        // itself (with RSP T&L it is no longer CPU time).
        if self.profile.is_some() {
            let t1 = now_us();
            unsafe { ffi::trino_drain() }
            // Plain load and store (one thread; no read-modify-write
            // atomics needed on the VR4300).
            let d = now_us().wrapping_sub(t1);
            DRAIN_US.store(
                DRAIN_US.load(Ordering::Relaxed).wrapping_add(d),
                Ordering::Relaxed,
            );
        }
        self.charge(t0, |s| &mut s.end);
    }

    fn fill_rect(&mut self, rect: trino_core::Rect, color: Color) {
        self.flush_model_batch();
        trino_core::zone!("2d");
        let t0 = self.tick();
        let pack = |a: f32, b: f32| {
            (((a + 0.5) as i32 as u32 & 0xFFFF) << 16) | ((b + 0.5) as i32 as u32 & 0xFFFF)
        };
        let (x, y) = (rect.pos.x, rect.pos.y);
        // Round the edges (not the size): adjacent rectangles stay seamless.
        let (x1, y1) = (
            (x + rect.size.x + 0.5) as i32,
            (y + rect.size.y + 0.5) as i32,
        );
        let (x0, y0) = ((x + 0.5) as i32, (y + 0.5) as i32);
        let wh = pack((x1 - x0) as f32, (y1 - y0) as f32);
        unsafe { ffi::trino_fill_rect(pack(x0 as f32, y0 as f32), wh, pack_color(color)) };
        self.frame_stats.sprites += 1;
        self.charge(t0, |s| &mut s.sprites);
    }

    fn draw_text(&mut self, font: FontId, pos: Vec2, text: &str, params: &TextParams) {
        let Some(entry) = self.fonts.get(&font.0).cloned() else {
            self.frame_stats.not_loaded += 1;
            return;
        };
        let Some(parsed) = entry.font() else {
            return;
        };
        let atlas = trino_core::text::atlas_of(font);
        // Fast path: integer scale and an atlas that fits TMEM whole — one
        // upload, then a texture rectangle per glyph.
        let k = params.scale as u32;
        if k >= 1
            && params.scale == k as f32
            && let Some(entry) = self.sprites.get(&atlas.0)
        {
            let ptr = entry.ptr;
            self.flush_model_batch();
            trino_core::zone!("2d");
            let t0 = self.tick();
            if unsafe { ffi::trino_text_begin(ptr, pack_color(params.tint)) } == 1 {
                // Glyphs go to the shim in runs (one call per run, not per
                // glyph).
                let mut run = [0u32; 3 * TEXT_RUN];
                let mut n = 0usize;
                let mut glyphs = 0u32;
                trino_core::text::layout(&parsed, pos, text, params, &mut |r, at| {
                    let xy = ((at.x as i32 as u32 & 0xFFFF) << 16) | (at.y as i32 as u32 & 0xFFFF);
                    let st = ((r.pos.x as u32) << 16) | r.pos.y as u32;
                    let wh = ((r.size.x as u32) << 16) | r.size.y as u32;
                    run[3 * n..3 * n + 3].copy_from_slice(&[xy, st, wh]);
                    n += 1;
                    if n == TEXT_RUN {
                        unsafe { ffi::trino_text_run(run.as_ptr(), n as u32, k) };
                        n = 0;
                    }
                    glyphs += 1;
                });
                if n > 0 {
                    unsafe { ffi::trino_text_run(run.as_ptr(), n as u32, k) };
                }
                self.frame_stats.sprites += glyphs;
                self.charge(t0, |s| &mut s.sprites);
                return;
            }
            self.charge(t0, |s| &mut s.sprites);
        }
        trino_core::text::draw(self, atlas, &parsed, pos, text, params);
    }

    fn measure_text(&self, font: FontId, text: &str, scale: f32) -> Vec2 {
        self.fonts
            .get(&font.0)
            .and_then(|e| e.font())
            .map_or(Vec2::ZERO, |f| f.measure(text, scale))
    }

    fn stats(&self) -> FrameStats {
        self.last_stats
    }

    fn read_pixel(&mut self, x: u32, y: u32) -> Option<Color> {
        let c = unsafe { ffi::trino_debug_pixel(x, y) };
        (c != 0).then(|| Color::rgba((c >> 24) as u8, (c >> 16) as u8, (c >> 8) as u8, c as u8))
    }
}

/// [`N64Renderer::draw_rigid`]'s pose and parts, kept between draws.
pub struct RigidScratch {
    joints: [Mat34; MAX_JOINTS],
    parts: [RspPart; MAX_JOINTS],
}

/// Flat RSP copies by (mesh, part, scale ratios): see `N64Renderer::rsp_flat`.
/// The part is a rigid mesh's joint, or [`WHOLE`].
type FlatKey = (u32, u32, [u16; 3]);
type FlatCopies = BTreeMap<FlatKey, Option<RspMesh>>;
/// A flat copy of the whole mesh (not a rigid part).
const WHOLE: u32 = u32::MAX;

/// The flat key's part of a draw of submesh `slot` ([`MeshLayout::submesh_slot`]):
/// [`WHOLE`] for a whole mesh, `WHOLE - slot` for a submesh (a rigid part is
/// a joint, below [`MAX_JOINTS`]: no clash).
const fn flat_part(slot: u8) -> u32 {
    WHOLE - slot as u32
}

/// A rigid mesh's RSP parts by joint and their bind-pose spheres.
pub struct RigidCopy {
    parts: Vec<Option<RspMesh>>,
    bounds: [Option<(Vec3, f32)>; MAX_JOINTS],
}

/// Bake a flat RSP copy (`rsp::build_flat`) on its first draw under these
/// scale ratios.
fn bake_flat(copies: &mut FlatCopies, key: FlatKey, mesh: &Mesh) {
    if !copies.contains_key(&key) {
        bake_flat_cold(copies, key, mesh);
    }
}

/// Cold: once per mesh, and castle64 never draws flat.
#[cold]
#[inline(never)]
fn bake_flat_cold(copies: &mut FlatCopies, key: FlatKey, mesh: &Mesh) {
    // A joint's part, or a whole mesh or submesh (`flat_part`).
    let part = (key.1 < MAX_JOINTS as u32).then_some(key.1 as usize);
    copies.insert(key, rsp::build_flat(mesh, part, key.2));
}

/// The RSP parts of rigid mesh `mesh` ([`RigidCopy`]).
#[cold]
#[inline(never)]
fn rigid_copy(mesh: &Mesh) -> RigidCopy {
    RigidCopy {
        parts: (0..mesh.joint_count())
            .map(|j| rsp::build_part(mesh, j))
            .collect(),
        bounds: core::array::from_fn(|j| {
            if j < mesh.joint_count() {
                rsp_part_bounds(mesh, j)
            } else {
                None
            }
        }),
    }
}

impl N64Renderer {
    /// A posed rigid draw on the RSP, a command per joint on screen
    /// (`rsp_rigid_draws`); `false` when a part needs the CPU path (the
    /// draw is then tessellated whole). Out of line: castle64's skinned
    /// characters are split into static parts already.
    #[inline(never)]
    fn draw_rigid(
        &mut self,
        model: ModelId,
        matrix: &Mat34,
        params: &ModelParams,
        rc: &RigidCopy,
    ) -> bool {
        let Some(entry) = self.meshes.get(&model.0) else {
            return false;
        };
        // SAFETY: the mesh map is only changed by `upload_mesh`, which a draw
        // never calls; the blob outlives this draw.
        let (tmdl, layout): &(Vec<u8>, MeshLayout) = unsafe { &*(entry as *const _) };
        // SAFETY: the pose table only changes in `push_pose` and
        // `begin_frame`, which a draw never calls.
        let poses: &[trino_core::anim::AnimPose] = unsafe { &*(self.poses.as_slice() as *const _) };
        // SAFETY: the pose cache only changes in `prepare_pose`,
        // `begin_frame` and mesh uploads, which a draw never calls past
        // this point.
        let cache: &[trino_core::render3d::PoseCacheEntry] =
            unsafe { &*(self.pose_cache.entries() as *const _) };
        let mesh = Mesh::from_layout(tmdl, layout)
            .with_poses(poses)
            .with_pose_cache(cache);
        let t0 = self.tick();
        // The pose and the parts in scratch the renderer keeps (5 KB a draw
        // to initialize on the stack otherwise).
        let mut scratch = self.rigid_scratch.take().unwrap_or_else(|| {
            alloc::boxed::Box::new(RigidScratch {
                joints: [Mat34::IDENTITY; MAX_JOINTS],
                parts: [RspPart {
                    joint: 0,
                    model: Mat34::IDENTITY,
                    mv: Mat34::IDENTITY,
                    draw: RspDraw {
                        light: Vec3::ZERO,
                        ambient: 1.0,
                        cull_back: true,
                    },
                }; MAX_JOINTS],
            })
        });
        let done = self.rigid_parts(model, matrix, params, rc, &mesh, &mut scratch, t0);
        self.rigid_scratch = Some(scratch);
        done
    }

    /// [`Self::draw_rigid`] with its scratch: the parts' commands, every one
    /// or none (`false`: a part lacks its RSP copy).
    #[allow(clippy::too_many_arguments)]
    fn rigid_parts(
        &mut self,
        model: ModelId,
        matrix: &Mat34,
        params: &ModelParams,
        rc: &RigidCopy,
        mesh: &Mesh,
        s: &mut RigidScratch,
        t0: u32,
    ) -> bool {
        mesh.pose(params.anim, &mut s.joints);
        let Ok(n) = rsp_rigid_draws(
            &self.tnl_ctx,
            mesh,
            matrix,
            params,
            &s.joints,
            &rc.bounds,
            &mut s.parts,
        ) else {
            return false;
        };
        let flat = params.shading == Shading::Flat;
        for p in &s.parts[..n] {
            let ok = if flat {
                let key = (model.0, p.joint as u32, flat_ratios(&p.model));
                bake_flat(&mut self.rsp_flat, key, mesh);
                self.rsp_flat.get(&key).is_some_and(Option::is_some)
            } else {
                rc.parts.get(p.joint).is_some_and(Option::is_some)
            };
            if !ok {
                return false;
            }
        }
        // The color words are the same for every part; a palette (GitHub
        // #122) takes them whatever the light, and its table.
        let palette = rsp_palette(mesh, params).map(|p| rsp::palette_entry(&p));
        let color = match palette {
            Some(_) => Some(rsp::color_entry(
                &rsp_color_terms(&self.tnl_ctx, params),
                matrix,
            )),
            None => rsp_color(&self.tnl_ctx, params).map(|c| rsp::color_entry(&c, matrix)),
        };
        self.frame_stats.models += 1;
        for (k, p) in s.parts[..n].iter().enumerate() {
            // The whole build is charged to the first part.
            let t = if k == 0 { t0 } else { self.tick() };
            let rm = if flat {
                let key = (model.0, p.joint as u32, flat_ratios(&p.model));
                self.rsp_flat.get(&key).and_then(Option::as_ref)
            } else {
                rc.parts.get(p.joint).and_then(Option::as_ref)
            };
            let Some(rm) = rm else {
                return false;
            };
            let cull = if p.draw.cull_back { self.rsp_cull } else { 2 };
            let mut words =
                rsp::draw_words(&self.tnl_ctx, &p.mv, &p.draw, params.tint, rm, cull, 0);
            let tris = rm.tris();
            match (&color, &palette) {
                (Some(c), Some(p)) => {
                    words[0] |= rsp::COLORED;
                    rsp::mark_palette(&mut words);
                    self.pending_rsp.push(words);
                    self.pending_rsp.push(*c);
                    self.queue_rsp(*p);
                }
                (Some(c), None) => {
                    words[0] |= rsp::COLORED;
                    self.pending_rsp.push(words);
                    self.queue_rsp(*c);
                }
                (None, _) => self.queue_rsp(words),
            }
            self.count_rsp(model, t, tris);
        }
        true
    }
}

/// RDRAM for the RSP water draws' per-frame data (water blocks, ring
/// segments): three buffers in turn, one per frame, so the CPU never
/// writes one the RSP may still be reading from the frame before. Written
/// through the cache and written back once ([`WaterArena::flush`]): a word
/// at a time to uncached memory costs ~45 cycles.
struct WaterArena {
    bufs: [*mut u8; WATER_ARENA_FRAMES],
    phys: [u32; WATER_ARENA_FRAMES],
    cur: usize,
    used: usize,
    /// Where this frame's bytes not yet written back start.
    dirty: usize,
}

const WATER_ARENA_FRAMES: usize = 3;
/// Bytes per frame: a dozen water draws and their rings, with room to
/// spare.
const WATER_ARENA_BYTES: usize = 16 * 1024;

impl WaterArena {
    const fn new() -> Self {
        WaterArena {
            bufs: [core::ptr::null_mut(); WATER_ARENA_FRAMES],
            phys: [0; WATER_ARENA_FRAMES],
            cur: 0,
            used: 0,
            dirty: 0,
        }
    }

    fn next_frame(&mut self) {
        self.cur = (self.cur + 1) % WATER_ARENA_FRAMES;
        self.used = 0;
        self.dirty = 0;
        if self.bufs[self.cur].is_null() {
            self.grow();
        }
    }

    /// This frame's buffer, allocated once (cold: the first frames only).
    #[cold]
    #[inline(never)]
    fn grow(&mut self) {
        let p = unsafe { ffi::trino_alloc_uncached(WATER_ARENA_BYTES as u32) } as *mut u8;
        if !p.is_null() {
            self.phys[self.cur] = unsafe { ffi::trino_phys_addr(p as *const c_void) };
            // The cached view of the same memory (KSEG0).
            self.bufs[self.cur] = (p as usize & !0x2000_0000) as *mut u8;
        }
    }

    /// `bytes` of this frame's buffer, 16-aligned: (cached pointer, RSP
    /// address). [`WaterArena::flush`] before the RSP reads it.
    fn alloc(&mut self, bytes: usize) -> Option<(*mut u8, u32)> {
        let bytes = bytes.div_ceil(16) * 16;
        if self.bufs[self.cur].is_null() || self.used + bytes > WATER_ARENA_BYTES {
            return None;
        }
        let at = self.used;
        self.used += bytes;
        // Every byte of it is written before the RSP reads it: no fill
        // from RDRAM (~80 us a frame of the river's writes, in ares).
        unsafe {
            ffi::trino_cache_create(self.bufs[self.cur].add(at) as *mut c_void, bytes as u32)
        };
        Some((
            unsafe { self.bufs[self.cur].add(at) },
            self.phys[self.cur] + at as u32,
        ))
    }

    /// Write back what was written since the last flush.
    fn flush(&mut self) {
        if self.used > self.dirty {
            let p = unsafe { self.bufs[self.cur].add(self.dirty) };
            unsafe {
                ffi::trino_cache_writeback(p as *const c_void, (self.used - self.dirty) as u32)
            };
            self.dirty = self.used;
        }
    }
}

/// Copy `bytes` to arena memory at `dst` (cached; [`WaterArena::flush`]).
fn write_arena(dst: *mut u8, bytes: &[u8]) {
    unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len()) };
}

/// One RSP water command: its texture and blend bound by the binding in its
/// entry (`rsp::WATER_BIND`, as `flush_water` binds a CPU group) unless
/// `bound` says the last water command left them so, then the command.
#[cold]
#[inline(never)]
fn submit_water(
    sprites: &BTreeMap<u32, SpriteEntry>,
    w: &[u32; rsp::DRAW_WORDS],
    e: &[u32; rsp::DRAW_WORDS],
    bound: &mut [u32; 4],
) {
    let bind = &e[rsp::WATER_BIND..rsp::WATER_BIND + 4];
    let Some(base) = sprites.get(&bind[0]) else {
        return;
    };
    if !words_eq(bound, bind) {
        let detail = sprites
            .get(&bind[1])
            .map_or(core::ptr::null_mut(), |s| s.ptr);
        unsafe { ffi::trino_3d_water(base.ptr, detail, bind[2], bind[3]) };
        bound.copy_from_slice(bind);
    }
    unsafe { ffi::trino_rsp_draw_water(w.as_ptr(), e.as_ptr()) };
}

/// Words of a [`WaterMemo`] key: the model, the memo generation, the
/// matrix, the surface (tint, shading, texture, filter, detail, gloss) and
/// the water's own fields and the view's translation.
const WATER_KEY: usize = 29;
/// Water draws remembered at once (the showcase's river has six pieces).
const WATER_MEMOS: usize = 32;

/// A water draw remembered across frames (`N64Renderer::water_memo`): what
/// its RSP commands need that only the camera, the light or the draw itself
/// change. A frame then writes only the swell's phases, the ripples, the
/// scroll and the rings' segments: a rebuild costs the eligibility test (a
/// walk over the mesh near the camera) and ~150 float conversions.
struct WaterMemo {
    key: [u32; WATER_KEY],
    /// The margin (`rsp_water_margin`'s bits) the answer was made with.
    margin: u32,
    /// The RSP command, or `None`: the draw stays on the CPU.
    cmd: Option<alloc::boxed::Box<WaterCmd>>,
    /// Which ripples (their position's bits) fall on the surface
    /// (`ripple_over_surface`), as last asked.
    owners: [(u64, bool); MAX_RIPPLES],
    /// The CPU path culled the draw whole under this key and margin: it
    /// is culled again without the T&L (a river piece behind the camera).
    culled: bool,
    /// The last frame (`N64Renderer::water_frame_no`) that drew it.
    seen: u32,
}

/// A remembered water draw's RSP commands (see [`WaterMemo`]).
struct WaterCmd {
    words: [u32; rsp::DRAW_WORDS],
    /// The entry: color and texture words and the binding; the scroll, the
    /// detail layer's scroll and the block's address are this frame's.
    entry: [u32; rsp::DRAW_WORDS],
    /// The water block's static part, in RDRAM at `block_phys` (written
    /// back once); its swell phases and ripples are the frame's
    /// ([`WaterNow::publish`]).
    block: StaticBlock,
    block_phys: u32,
    tris: u32,
    /// The texture's size in texels.
    size: [f32; 2],
    /// The rings' command (world space, both faces), entry and block; their
    /// segment table, segment count and the block's phases are this
    /// frame's.
    ring: [[u32; rsp::DRAW_WORDS]; 2],
    ring_block: StaticBlock,
    ring_phys: u32,
    /// The surface's rest height, where its rings lie (`water_plane`).
    plane: f32,
}

/// A water block's static part (`rsp::WATER_FRAME_PART` bytes), aligned for
/// the RSP's DMA.
#[repr(C, align(16))]
struct StaticBlock([u8; rsp::WATER_FRAME_PART]);

impl StaticBlock {
    fn of(b: &[u8; rsp::WATER_BLOCK]) -> StaticBlock {
        let mut s = StaticBlock([0; rsp::WATER_FRAME_PART]);
        s.0.copy_from_slice(&b[..rsp::WATER_FRAME_PART]);
        s
    }

    /// Its RSP address, the bytes written back from the cache.
    fn publish(&self) -> u32 {
        let p = self.0.as_ptr() as *const c_void;
        unsafe { ffi::trino_cache_writeback(p, rsp::WATER_FRAME_PART as u32) };
        unsafe { ffi::trino_phys_addr(p) }
    }
}

fn water_key(
    model: ModelId,
    generation: u32,
    view: &Mat34,
    matrix: &Mat34,
    params: &ModelParams,
) -> [u32; WATER_KEY] {
    let mut k = [0u32; WATER_KEY];
    k[0] = model.0;
    k[1] = generation;
    for (r, row) in matrix.m.iter().enumerate() {
        for (c, v) in row.iter().enumerate() {
            k[2 + r * 4 + c] = v.to_bits();
        }
    }
    let t = params.tint;
    k[14] = u32::from_be_bytes([t.r, t.g, t.b, t.a]);
    k[15] = params.shading as u32
        | (params.double_sided as u32) << 8
        | (params.filter as u32) << 16
        | (params.gloss as u32) << 24;
    k[16] = params.texture.map_or(0, |s| s.0);
    k[17] = params
        .detail
        .map_or(0, |d| d.sprite.0 ^ (d.scale_log2 as u32) << 28);
    if let Some(w) = params.water {
        let f = [
            w.flow_speed.x,
            w.flow_speed.y,
            w.detail_flow.x,
            w.detail_flow.y,
            w.wave_amplitude,
            w.wave_frequency,
            w.ripple_responsiveness,
        ];
        for (i, v) in f.iter().enumerate() {
            k[18 + i] = v.to_bits();
        }
        k[25] = 1;
    }
    // The view's translation: a pan keeps the generation.
    for r in 0..3 {
        k[26 + r] = view.m[r][3].to_bits();
    }
    k
}

/// The frame's [`WaterNow`] of a water material (`params`) under `ctx`.
#[cold]
#[inline(never)]
fn water_now(
    ctx: &TnlContext,
    params: &ModelParams,
    frame: u32,
    key: [u32; 9],
    filter: TexFilter,
) -> Option<alloc::boxed::Box<WaterNow>> {
    let ws = water_rsp_frame(ctx, params)?;
    let w = params.water?;
    let b = TexBind::model(0, params, filter).with_water(&w, ctx.water().time);
    let [u, v] = b.water.unwrap_or([0, 0]);
    let mut now = alloc::boxed::Box::new(WaterNow {
        frame,
        key,
        ws,
        patch: [0; rsp::WATER_BLOCK],
        detail: (u as u32) << 16 | v as u32,
        part: [0; 2],
    });
    rsp::patch_water(&mut now.patch, &ws, true);
    Some(now)
}

/// The entry of `cmd` for this frame (`ws`, the water clock `time`): the
/// block with the swell's phases and the ripples in `arena`, the scrolls
/// and the block's address. `filter` is the renderer's default.
fn water_entry(now: &WaterNow, cmd: &WaterCmd) -> [u32; rsp::DRAW_WORDS] {
    let mut e = cmd.entry;
    let q = |v: f32| to_i32(v * 32.0).clamp(-32768, 32767) as i16 as u16 as u32;
    let uv = now.ws.uv;
    e[rsp::COLOR_WORDS + 2] = q(uv.x * cmd.size[0]) << 16 | q(uv.y * cmd.size[1]);
    e[rsp::WATER_PTRS] = cmd.block_phys;
    e[rsp::WATER_PTRS + 1] = now.part[0];
    e[rsp::WATER_BIND + 3] = now.detail;
    e
}

/// What every draw of one water material shares in a frame
/// (`N64Renderer::water_now`): its `water_rsp_frame` terms, the water
/// block's parts they set (the swell's phases, the ripples) and the
/// detail layer's scroll. Made by the frame's first draw of the material.
struct WaterNow {
    frame: u32,
    /// The water's fields and gloss (bits), the detail layer's scale.
    key: [u32; 9],
    ws: WaterRsp,
    /// A water block whose phases and ripples are this frame's.
    patch: [u8; rsp::WATER_BLOCK],
    /// The detail layer's scroll (`trino_3d_water`'s u << 16 | v).
    detail: u32,
    /// The RSP addresses of the frame's part of every block: a surface's
    /// (with the ripples), a ring's (without), from [`WaterNow::publish`].
    part: [u32; 2],
}

impl WaterNow {
    fn key(params: &ModelParams) -> [u32; 9] {
        let w = params.water.unwrap_or_default();
        [
            w.flow_speed.x.to_bits(),
            w.flow_speed.y.to_bits(),
            w.detail_flow.x.to_bits(),
            w.detail_flow.y.to_bits(),
            w.wave_amplitude.to_bits(),
            w.wave_frequency.to_bits(),
            w.ripple_responsiveness.to_bits(),
            params.gloss as u32,
            params.detail.map_or(0, |d| 1 + d.scale_log2 as u32),
        ]
    }

    /// Bring the frame's parts up to `ctx`'s water clock and ripples: what
    /// `water_rsp_frame` would give (the swell's phases, every ripple, the
    /// scroll), in place, without the rest of its terms.
    fn refresh(&mut self, ctx: &TnlContext, params: &ModelParams, frame: u32, filter: TexFilter) {
        let Some(w) = params.water else {
            return;
        };
        let state = ctx.water();
        let time = state.time;
        self.ws.waves = trino_core::water::WaveSet::new(&w, time);
        let mut n = 0;
        if w.ripple_responsiveness != 0.0 {
            for r in state.ripples() {
                self.ws.ripples[n] = *r;
                n += 1;
            }
        }
        self.ws.n_ripples = n;
        self.ws.uv = w.scroll(time).0;
        let b = TexBind::model(0, params, filter).with_water(&w, time);
        let [u, v] = b.water.unwrap_or([0, 0]);
        self.detail = (u as u32) << 16 | v as u32;
        rsp::patch_water(&mut self.patch, &self.ws, true);
        self.frame = frame;
    }

    /// Put the frame's part of the blocks (the swell's phases, the ripples)
    /// in `arena`, once for every draw of the material: a surface's and a
    /// ring's (its ripples cleared). `false`: no room.
    fn publish(&mut self, arena: &mut WaterArena) -> bool {
        const PART: usize = rsp::WATER_BLOCK - rsp::WATER_FRAME_PART;
        let Some((ptr, phys)) = arena.alloc(2 * PART) else {
            return false;
        };
        let at = rsp::WATER_FRAME_PART;
        write_arena(ptr, &self.patch[at..]);
        let ring = unsafe { ptr.add(PART) };
        write_arena(ring, &self.patch[at..at + 0x20]);
        // No ripples: their count (the part's last row) and the rows
        // before it are never read.
        unsafe { core::ptr::write_bytes(ring.add(0x20), 0, PART - 0x20) };
        arena.flush();
        self.part = [phys, phys + PART as u32];
        true
    }
}

impl N64Renderer {
    /// A water draw on the RSP (`rsp_trino_water`): the surface displaced
    /// by the swell and the ripples, lit and shaded by the overlay, and its
    /// rings as more of the overlay's triangles where the RSP can draw them
    /// (`ring_on_rsp`; the others are CPU triangles). `false` when the draw
    /// needs the CPU path (`rsp_check`'s water rule).
    #[inline(never)]
    fn draw_water_rsp(&mut self, model: ModelId, matrix: &Mat34, params: &ModelParams) -> bool {
        let t0 = self.tick();
        self.water_cpu_memo = None;
        let Some(w) = params.water else {
            return false;
        };
        let ctx = &self.tnl_ctx;
        let key = water_key(model, self.memo_gen, &ctx.projection().0, matrix, params);
        let margin = rsp_water_margin(&ctx, &w).to_bits();
        let at = match self
            .water_memo
            .iter()
            .position(|m| m.key[0] == key[0] && words_eq(&m.key, &key))
        {
            Some(i) if self.water_memo[i].margin == margin => {
                self.water_memo[i].seen = self.water_frame_no;
                prof::bump(prof::Counter::WaterHit);
                i
            }
            found => {
                prof::bump(prof::Counter::WaterMiss);
                let cmd = self.water_build(model, matrix, params, 0);
                let memo = WaterMemo {
                    key,
                    margin,
                    cmd,
                    owners: [(u64::MAX, false); MAX_RIPPLES],
                    culled: false,
                    seen: self.water_frame_no,
                };
                // A replaced command's blocks may still be read by the RSP
                // for a frame or two (the queue runs behind the CPU).
                let frame = self.water_frame_no;
                match found {
                    Some(i) => {
                        if let Some(old) = self.water_memo[i].cmd.take() {
                            self.water_grave.push((frame, old));
                        }
                        self.water_memo[i] = memo;
                        i
                    }
                    None => {
                        if self.water_memo.len() == WATER_MEMOS {
                            let before = self.water_memo.len();
                            // Full: drop what the last two frames didn't draw
                            // (an earlier scene's, a camera's old pans), all
                            // of it if that frees nothing.
                            let grave = &mut self.water_grave;
                            let mut keep = |m: &mut WaterMemo, stale: bool| {
                                if stale && let Some(old) = m.cmd.take() {
                                    grave.push((frame, old));
                                }
                                !stale
                            };
                            self.water_memo
                                .retain_mut(|m| keep(m, frame.wrapping_sub(m.seen) > 1));
                            if self.water_memo.len() == WATER_MEMOS {
                                self.water_memo.retain_mut(|m| keep(m, true));
                            }
                            let dropped = before - self.water_memo.len();
                            prof::add(prof::Counter::WaterEvict, dropped as u32);
                        }
                        self.water_memo.push(memo);
                        self.water_memo.len() - 1
                    }
                }
            }
        };
        let Some(cmd) = self.water_memo[at].cmd.take() else {
            if self.water_memo[at].culled {
                let culled = TnlStats {
                    culled: 1,
                    ..TnlStats::default()
                };
                self.frame_stats.models += 1;
                self.frame_stats.tnl.add(&culled);
                if let Some(p) = &mut self.profile {
                    p.record_model(model, now_us().wrapping_sub(t0), &culled);
                }
                return true;
            }
            self.water_cpu_memo = Some(at);
            return false;
        };
        let done = self.water_frame(model, matrix, params, &cmd, at, t0);
        self.water_memo[at].cmd = Some(cmd);
        done
    }

    /// This frame's part of a remembered water draw `cmd` (memo `at`): the
    /// block, the entry, the rings; then the commands go out (streaming)
    /// or wait for the batch's water bucket.
    fn water_frame(
        &mut self,
        model: ModelId,
        matrix: &Mat34,
        params: &ModelParams,
        cmd: &WaterCmd,
        at: usize,
        t0: u32,
    ) -> bool {
        trino_core::zone!("water frame");
        let ctx = &self.tnl_ctx;
        let key = WaterNow::key(params);
        let frame = self.water_frame_no;
        match &mut self.water_now {
            Some(n) if words_eq(&n.key, &key) => {
                if n.frame != frame {
                    n.refresh(ctx, params, frame, self.tex_filter);
                    if !n.publish(&mut self.water_arena) {
                        n.frame = frame.wrapping_sub(1);
                        return false;
                    }
                }
            }
            slot => {
                let Some(mut now) = water_now(ctx, params, frame, key, self.tex_filter) else {
                    return false;
                };
                if !now.publish(&mut self.water_arena) {
                    return false;
                }
                *slot = Some(now);
            }
        }
        let Some(now) = self.water_now.as_deref() else {
            return false;
        };
        let ws = now.ws;
        let ring_part = now.part[1];
        let e = water_entry(now, cmd);
        let time = ctx.water().time;
        if self.rsp_stream {
            // Streaming: the surface goes out now, before its rings are
            // built, so the RSP draws it while the CPU works on. What the
            // batch holds before it must be drawn first (water blends over
            // it).
            if !self.pending_tris.is_empty() || !self.pending_rsp.is_empty() {
                self.flush_cpu_batch();
                if !self.pending_rsp.is_empty() {
                    self.submit_rsp();
                }
                self.water_bound = [0; 4];
            }
            submit_water(&self.sprites, &cmd.words, &e, &mut self.water_bound);
            unsafe { ffi::trino_rsp_flush() };
        } else {
            self.pending_water_rsp.push([cmd.words, e]);
        }
        // The rings: which ripples fall on this surface, remembered per
        // ripple position (a walk over its triangles otherwise).
        trino_core::zone!("water rings");
        let ctx = &self.tnl_ctx;
        let owners = &mut self.water_memo[at].owners;
        let meshes = &self.meshes;
        let mut rings = [Ring::NONE; MAX_RIPPLES];
        let n = water_rings_with(&ws, cmd.plane, &mut rings, &mut |r| {
            let bits = (r.pos.x.to_bits() as u64) << 32 | r.pos.y.to_bits() as u64;
            match owners.iter().find(|o| o.0 == bits) {
                Some(o) => o.1,
                None => {
                    let owns = meshes.get(&model.0).is_some_and(|(tmdl, layout)| {
                        ripple_over_surface(&Mesh::from_layout(tmdl, layout), matrix, r.pos)
                    });
                    owners.copy_within(..MAX_RIPPLES - 1, 1);
                    owners[0] = (bits, owns);
                    owns
                }
            }
        });
        let mut mask = 0u8;
        for (i, r) in rings[..n].iter().enumerate() {
            if ring_on_rsp(ctx, r, &ws.waves) {
                mask |= 1 << i;
            }
        }
        // The RSP's rings: one command, a segment each (after every water
        // surface: `flush_water`).
        let k = mask.count_ones() as usize;
        if k > 0
            && let Some((ptr, phys)) = self.water_arena.alloc(16 * k + k * rsp::RING_SEG_BYTES)
        {
            let table = 16 * k;
            for (j, r) in rings[..n]
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .map(|(_, r)| r)
                .enumerate()
            {
                let at = table + j * rsp::RING_SEG_BYTES;
                let entry = rsp::ring_entry(phys + at as u32);
                write_arena(unsafe { ptr.add(16 * j) }, &entry);
                unsafe { rsp::ring_segment(ptr.add(at), r, &self.ring_unit) };
            }
            let [mut rw, mut re] = cmd.ring;
            rw[1] = phys;
            rw[2] = (k as u32) << 16 | (rw[2] & 0xFFFF);
            re[rsp::WATER_PTRS] = cmd.ring_phys;
            re[rsp::WATER_PTRS + 1] = ring_part;
            re[rsp::WATER_BIND..rsp::WATER_BIND + 4]
                .copy_from_slice(&e[rsp::WATER_BIND..rsp::WATER_BIND + 4]);
            self.pending_ring_rsp.push([rw, re]);
        } else {
            mask = 0;
        }
        let mut cpu = TnlStats::default();
        if mask.count_ones() as usize != n
            && let Some((tmdl, layout)) = self.meshes.get(&model.0)
        {
            let mesh = Mesh::from_layout(tmdl, layout);
            let before = self.pending_water.len();
            let pending = &mut self.pending_water;
            cpu = trino_core::render3d::tessellate_ripples_except(
                ctx,
                &mesh,
                matrix,
                params,
                mask,
                &mut |tri| pending.push(tri),
            );
            let added = self.pending_water.len() - before;
            let t = mesh.texture_for(params).map_or(0, |t| t.0);
            let w = params.water.unwrap_or_default();
            let bind = TexBind::model(t, params, self.tex_filter).with_water(&w, time);
            self.pending_water_tex
                .extend(core::iter::repeat_n(Some(bind), added));
        }
        self.water_arena.flush();
        self.frame_stats.models += 1;
        let ring_tris = mask.count_ones() * 2 * trino_core::render3d::RING_SEGMENTS as u32;
        self.count_rsp_with(model, t0, cmd.tris + ring_tris, &cpu);
        true
    }

    /// Build a water draw's remembered commands (`None`: it stays on the
    /// CPU). `debug_phys` as `rsp::draw_words`' (the oracle's read-back).
    #[cold]
    #[inline(never)]
    fn water_build(
        &mut self,
        model: ModelId,
        matrix: &Mat34,
        params: &ModelParams,
        debug_phys: u32,
    ) -> Option<alloc::boxed::Box<WaterCmd>> {
        let ctx = self.tnl_ctx.with_water(&self.water_state);
        let (tmdl, layout) = self.meshes.get(&model.0)?;
        let mesh = Mesh::from_layout(tmdl, layout);
        if !self.rsp_water.contains_key(&model.0) {
            let copy = rsp_water_mesh_check(&mesh)
                .ok()
                .and_then(|_| rsp::build(&mesh));
            self.rsp_water.insert(model.0, copy);
        }
        let rm = self.rsp_water.get(&model.0)?.as_ref()?;
        let mv = ctx.projection().0.mul(matrix);
        let d = rsp_eligible_mv(&ctx, &mesh, matrix, &mv, params)?;
        let t = mesh.texture_for(params)?;
        let size = self.sprites.get(&t.0)?.size;
        let ws = water_rsp(&ctx, &mesh, matrix, params)?;
        let cull = if d.cull_back { self.rsp_cull } else { 2 };
        let words = rsp::draw_words(&ctx, &mv, &d, params.tint, rm, cull, debug_phys);
        let c = rsp_color_terms(&ctx, params);
        let mut entry = rsp::tex_entry(&c, &mv, size, [0.0, 0.0], [0; 3]);
        let b = TexBind::model(t.0, params, self.tex_filter);
        let detail = b.detail.filter(|d| self.sprites.contains_key(&d.sprite.0));
        entry[rsp::WATER_BIND] = t.0;
        entry[rsp::WATER_BIND + 1] = detail.map_or(0, |d| d.sprite.0);
        entry[rsp::WATER_BIND + 2] = ((b.filter == TexFilter::Point) as u32) << 1
            | detail.map_or(0, |d| (d.scale_log2 as u32) << 4);
        // The rings: world space (the view is their `view · model`), both
        // faces, white, fogged like the surface; the overlay keeps their
        // vertex color (the ring block).
        let view = ctx.projection().0;
        let ring_draw = RspDraw {
            cull_back: false,
            ..d
        };
        let ring_words =
            rsp::draw_words_at(&ctx, &view, &ring_draw, Color::WHITE, (0, 0, true), 2, 0);
        let ring_entry = rsp::tex_entry(&c, &view, size, [0.0, 0.0], [0; 3]);
        let mut cmd = alloc::boxed::Box::new(WaterCmd {
            words,
            entry,
            block: StaticBlock::of(&rsp::water_block(&ctx, matrix, &ws, false)),
            block_phys: 0,
            tris: rm.tris(),
            size,
            ring: [ring_words, ring_entry],
            ring_block: StaticBlock::of(&rsp::water_block(&ctx, &Mat34::IDENTITY, &ws, true)),
            ring_phys: 0,
            plane: water_plane(&mesh, matrix),
        });
        cmd.block_phys = cmd.block.publish();
        cmd.ring_phys = cmd.ring_block.publish();
        Some(cmd)
    }

    /// A water draw's RSP command (keep it until the RSP has read its
    /// block) and entry for this frame, its triangles and its texture
    /// binding (the oracle: no memo). `debug_phys` as
    /// `rsp::draw_words`'.
    fn water_command(
        &mut self,
        model: ModelId,
        matrix: &Mat34,
        params: &ModelParams,
        debug_phys: u32,
    ) -> Option<(
        alloc::boxed::Box<WaterCmd>,
        [u32; rsp::DRAW_WORDS],
        u32,
        TexBind,
    )> {
        let cmd = self.water_build(model, matrix, params, debug_phys)?;
        let ctx = self.tnl_ctx.with_water(&self.water_state);
        let (tmdl, layout) = self.meshes.get(&model.0)?;
        let mesh = Mesh::from_layout(tmdl, layout);
        let now = water_now(&ctx, params, 0, WaterNow::key(params), self.tex_filter)?;
        let time = ctx.water().time;
        let mut now = now;
        if !now.publish(&mut self.water_arena) {
            return None;
        }
        let e = water_entry(&now, &cmd);
        self.water_arena.flush();
        let t = mesh.texture_for(params)?;
        let b = TexBind::model(t.0, params, self.tex_filter).with_water(&params.water?, time);
        let tris = cmd.tris;
        Some((cmd, e, tris, b))
    }
}

impl N64Renderer {
    /// The water overlay against the CPU path (`water_vertex`): a water
    /// draw's first segment, screen position, depth, color and S, T per
    /// vertex, under the frame's camera and light and `time`, `ripples`.
    pub fn rsp_water_oracle(
        &mut self,
        model: ModelId,
        matrix: &Mat34,
        params: &ModelParams,
        time: f32,
        ripples: &[Ripple],
    ) -> Result<alloc::string::String, alloc::string::String> {
        self.begin_frame(Color::BLACK);
        self.water_state = WaterState::new(time, ripples, self.caps.max_ripples);
        let Some((tmdl, layout)) = self.meshes.get(&model.0).cloned() else {
            return Err("mesh not registered".into());
        };
        let mesh = Mesh::from_layout(&tmdl, &layout);
        let probe = unsafe { ffi::trino_alloc_uncached(32 * 24) } as *mut u8;
        let phys = unsafe { ffi::trino_phys_addr(probe as *const c_void) };
        // `cmd` holds the static block the RSP DMAs (`e`'s block address):
        // it lives until the queue has drained. Dropping it at the end of
        // `water_command` let the second oracle read a freed block (a layout
        // that reused the memory failed the ripple check, CI 2026-10-19).
        let Some((cmd, e, _, _)) = self.water_command(model, matrix, params, phys) else {
            return Err("water draw not RSP-eligible".into());
        };
        submit_water(&self.sprites, &cmd.words, &e, &mut [0; 4]);
        self.end_frame();
        unsafe { ffi::trino_drain() };
        drop(cmd);
        let Some(Some(rm)) = self.rsp_water.get(&model.0) else {
            return Err("no water copy".into());
        };
        let seg0 = rm.seg0.clone();
        let ctx = self.tnl_ctx.with_water(&self.water_state);
        let (_, focal, screen) = ctx.projection();
        let (cx, cy) = (screen.x * 0.5, screen.y * 0.5);
        let size = mesh
            .texture_for(params)
            .and_then(|t| self.sprites.get(&t.0))
            .map_or([1.0, 1.0], |s| s.size);
        let ws = water_rsp(&ctx, &mesh, matrix, params);
        let scroll = ws.map_or(Vec2::new(0.0, 0.0), |w| w.uv);
        let (mut dxy, mut dz, mut dc, mut dst) = (0i32, 0i32, 0i32, 0i32);
        let mut worst = alloc::string::String::new();
        for (k, &g) in seg0.iter().enumerate() {
            let g = g as usize;
            let rd = |o: usize| unsafe { probe.add(k * 24 + o).read_volatile() };
            let rd16 = |o: usize| i16::from_be_bytes([rd(o), rd(o + 1)]) as i32;
            let Some((p, c)) = water_vertex(&ctx, &mesh, matrix, params, g) else {
                return Err("not a water draw".into());
            };
            let ex = ((cx + p.x * focal / p.z) * 4.0) as i32;
            let ey = ((cy - p.y * focal / p.z) * 4.0) as i32;
            let ez = ((1.0 - ctx.near() / p.z) * 32767.0) as i32;
            dxy = dxy.max((rd16(0) - ex).abs()).max((rd16(2) - ey).abs());
            dz = dz.max((rd16(4) - ez).abs());
            let got = [rd(8), rd(9), rd(10), rd(11)];
            let want = [c.r, c.g, c.b, c.a];
            let d = (0..4)
                .map(|ch| (got[ch] as i32 - want[ch] as i32).abs())
                .max()
                .unwrap_or(0);
            if d > dc {
                worst = alloc::format!(" (vertex {k}: got {got:?}, want {want:?})");
            }
            dc = dc.max(d);
            let uv = mesh.uv(g);
            let es = ((uv.x + scroll.x) * size[0] * 32.0) as i32;
            let et = ((uv.y + scroll.y) * size[1] * 32.0) as i32;
            dst = dst.max((rd16(12) - es).abs()).max((rd16(14) - et).abs());
        }
        let msg = alloc::format!(
            "{} vertices: xy {dxy}/4 px, z {dz}/32767, color {dc}/255, st {dst}/32 texel{worst}",
            seg0.len()
        );
        if dxy > 4 || dz > 64 || dc > 6 || dst > 4 {
            Err(msg)
        } else {
            Ok(msg)
        }
    }
}

/// Keep a draw's command (and its colored or textured entry `extra`)
/// in the memo with what a camera pan needs to patch it.
#[allow(clippy::too_many_arguments)]
fn remember(
    memo: &mut [MemoSlot<MEMO_WORDS>],
    ctx: &TnlContext,
    k: MemoKey,
    words: &[u32; rsp::DRAW_WORDS],
    extra: &[u32; MEMO_ENTRY],
    mv: &Mat34,
    mesh: &Mesh,
    matrix: &Mat34,
    tris: u32,
    now: u32,
) {
    let Some(pan) = RspPan::new(&ctx.projection().0, mv, mesh, matrix) else {
        return;
    };
    let mut entry = [0u32; MEMO_WORDS];
    entry[..rsp::DRAW_WORDS].copy_from_slice(words);
    entry[MEMO_COLOR..].copy_from_slice(extra);
    let v = &ctx.projection().0.m;
    let aux = [
        pan.s[0], pan.s[1], pan.s[2], pan.q[0], pan.q[1], pan.q[2], pan.r2, v[0][3], v[1][3],
        v[2][3],
    ];
    for (i, a) in aux.iter().enumerate() {
        entry[rsp::DRAW_WORDS + i] = a.to_bits();
    }
    prof::note_store(memo, &k);
    memo::store_at(memo, k, entry, tris, now);
}

/// A blank triangle (scratch arrays).
const EMPTY_TRI: ScreenTri = ScreenTri {
    pts: [Vec2::ZERO; 3],
    colors: [Color::BLACK; 3],
    depth: 0.0,
    z: [0.0; 3],
    uv: [Vec2::ZERO; 3],
    w: [1.0; 3],
};

/// The draw memo's slots for this console: [`MEMO_SLOTS_BASE`] without
/// the Expansion Pak.
fn memo_slots() -> usize {
    if crate::runtime::memory_size() > 4 * 1024 * 1024 {
        MEMO_SLOTS
    } else {
        MEMO_SLOTS_BASE
    }
}
