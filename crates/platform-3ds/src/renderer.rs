//! citro2d sprite renderer (top screen 400x240, touch screen 320x240) via
//! the shim, plus gouraud triangles for the engine's software-T&L 3D
//! (`trino_core::render3d`), projected to whichever screen is current.

use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::rc::Rc;
use alloc::vec::Vec;
use core::ffi::c_void;

use trino_core::render3d::{
    Camera3, DEFAULT_LIGHT, GpuReject, GpuWater, Light, Mesh, MeshLayout, ScreenTri, TexBind,
    TexWrap, TnlContext, TnlScratch, TnlStats, gpu_check_mv, gpu_mesh_check, gpu_screen_matrix,
    gpu_water, painter_index, painter_key,
};
use trino_core::shadow::{self as sh, BLOB_TEXTURE_SIZE, PlanarDraw, SHADOW_Z_STEPS, ShadowPlan};
use trino_core::stereo::{Eye, LayerDepth, StereoCmd, StereoFrame, StereoMono, StereoSettings};
use trino_core::surface::place;
use trino_core::text::{BitmapFont, GlyphIndex};
use trino_core::{
    BillboardParams, Blend, Caps, Color, FontId, FrameStats, LightList, LocalLight, Mat34,
    Material, ModelId, ModelParams, Renderer, Ripple, Screen, ShadowFrame, ShadowPlane,
    ShadowSettings, ShadowTier, SpriteId, SpriteParams, TexFilter, TextParams, Transform3, Vec2,
    Vec3, WaterState,
};

use crate::ffi;
use crate::stereo::Stereo;

/// The top screen: the game's picture (what the T&L projects to there).
const SCREEN: Vec2 = Vec2::new(400.0, 240.0);
/// The touch screen (`set_screen(1)`).
const BOTTOM: Vec2 = Vec2::new(320.0, 240.0);
/// Bytes per vertex of a GPU T&L mesh (the shim's `TNL_VERTEX_BYTES`).
const GPU_VERTEX_BYTES: usize = 28;
/// Floats of uniforms per GPU T&L draw (`trino_gpu_draw`): the screen
/// matrix, then light, ambient, diffuse, tint, emissive, fog row and fog
/// color.
const GPU_UNIFORM_FLOATS: usize = 44;

struct SpriteEntry {
    ptr: *mut c_void,
}

/// citro2d layers by a per-draw z (larger = nearer, depth-tested). Bands:
/// sprites drawn before any 3D sit under the 3D range; sprites after the
/// first 3D flush (the HUD) sit above it.
const SPRITE_DEPTH_BG: f32 = 0.05;
const SPRITE_DEPTH_HUD: f32 = 0.9;
const TRI_DEPTH_BASE: f32 = 0.1;
const TRI_DEPTH_RANGE: f32 = 0.35;

/// A registered font: its glyph table and the direct index of its
/// codepoints below 256 (built once, at register).
struct FontEntry {
    table: Box<[u8]>,
    index: GlyphIndex,
}

impl FontEntry {
    fn font(&self) -> Option<BitmapFont<'_>> {
        BitmapFont::parse(&self.table)
            .ok()
            .map(|f| f.with_index(&self.index))
    }
}

pub struct N3dsRenderer {
    sprites: BTreeMap<u32, SpriteEntry>,
    /// TMDL blobs with their validated layout (parsed once, at register).
    meshes: BTreeMap<u32, (Vec<u8>, MeshLayout)>,
    /// The GPU T&L copies of the meshes that can take that path
    /// ([`gpu_mesh_check`]): shim handle and triangle count, by `(model,
    /// slot)`: slot 0 is a whole mesh, a model with submeshes (ADR 0059) has
    /// one copy per submesh under slots 1.. (each with only its own
    /// vertices).
    gpu_meshes: BTreeMap<(u32, u8), (*mut c_void, u32)>,
    /// Why each other mesh can never take it.
    gpu_mesh_rejects: BTreeMap<u32, GpuReject>,
    /// This frame's and the last frame's model draws left on the CPU, by
    /// reason ([`GpuReject::index`]).
    gpu_rejects: [u16; GpuReject::COUNT],
    last_gpu_rejects: [u16; GpuReject::COUNT],
    /// GPU T&L on (the default); off draws everything through the CPU's
    /// software T&L (`set_gpu_tnl`, the self-test's reference).
    gpu_on: bool,
    /// Microseconds spent waiting in `begin_frame` (the previous frame's
    /// GPU work and vsync) since the last [`take_wait_us`](Self::take_wait_us).
    wait_us: u32,
    /// Glyph tables by font handle (atlas = sprite with the same handle).
    fonts: BTreeMap<u32, Rc<FontEntry>>,
    frame_stats: FrameStats,
    last_stats: FrameStats,
    /// Current model batch: consecutive `draw_model` calls depth-sort
    /// together; flushed on sprite draws, camera changes and `end_frame`.
    pending_tris: Vec<ScreenTri>,
    /// Texture per pending triangle (parallel; filled once a textured draw
    /// joins the batch).
    /// (sprite handle, clamp) — clamp = billboard addressing.
    pending_tex: Vec<Option<TexBind>>,
    /// What `TexFilter::Default` means (`set_texture_filter`).
    tex_filter: TexFilter,
    /// Draw order of the pending batch: (texture group, painter key).
    order: Vec<(u64, u64)>,
    /// Vertex staging for one texture run (`trino_3d_draw` layout).
    verts: Vec<f32>,
    /// Depth for the next sprite draw (background before 3D, HUD after).
    sprite_depth: f32,
    /// 0 = top screen, 1 = touch screen (where draws go now).
    screen: u8,
    camera: Camera3,
    light: Light,
    /// Local lights of this frame (per vertex, `Caps::N3DS` cap).
    locals: LightList,
    /// This frame's layered poses (`push_pose`, issue #112): cleared at
    /// `begin_frame`, kept across both eyes' replays.
    poses: Vec<trino_core::anim::AnimPose>,
    /// This frame's poses given as matrices (`push_joint_pose`).
    joint_poses: crate::joints::JointPoses,
    /// What layered poses keep across frames (issue #136): inertial
    /// offsets, additive references. Empty until a pose needs it.
    pose_cache: trino_core::render3d::PoseCache<Vec<trino_core::render3d::PoseCacheEntry>>,
    /// T&L constants of `camera` + `light` + `locals`, rebuilt when one
    /// changes.
    tnl_ctx: TnlContext,
    /// The T&L's working memory, reused by every draw (boxed: ~9 KB).
    tnl_scratch: Box<TnlScratch>,
    caps: Caps,
    /// This frame's water clock and ripples (`set_water`, cleared at
    /// `begin_frame`).
    water_state: WaterState,
    /// The batch's water triangles and what each samples (with its detail
    /// layer's scroll): drawn after the batch, far to near, blended without
    /// writing depth.
    pending_water: Vec<ScreenTri>,
    pending_water_tex: Vec<Option<TexBind>>,
    /// The batch's additive triangles (`Blend::Add`, ADR 0043 §2) and what
    /// each samples: drawn last (`GPU_BLEND_ADD`, depth tested, not
    /// written).
    pending_add: Vec<ScreenTri>,
    pending_add_tex: Vec<Option<TexBind>>,
    /// Inside [`Self::draw_additive`]: the draw underneath is the plain one.
    adding: bool,
    /// Water meshes copied for the GPU water program (`water.v.pica`), by
    /// model, made on their first water draw (null: no linear memory).
    gpu_water_meshes: BTreeMap<u32, *mut c_void>,
    /// The batch's GPU water draws: drawn after its CPU triangles, before
    /// the CPU water (the ripple rings ride on top).
    pending_gpu_water: Vec<GpuWaterDraw>,
    /// Frames begun, and what unloaded asset groups left (issue #56): freed
    /// once the GPU is [`GRAVE_FRAMES`] frames past the last draw of it.
    frame_no: u32,
    grave: Vec<(u32, Grave)>,
    /// This frame's shadows (`set_shadows`, `set_shadow_receivers`;
    /// cleared at `begin_frame`; boxed: its receivers are ~1.3 KB), the
    /// batch's CPU shadow triangles (`true`: a blob's) and GPU T&L planar
    /// shadows, drawn after its opaque 3D and before its water, and the
    /// softness the shim's blob texture was made with.
    shadows: Box<ShadowFrame>,
    pending_shadow: Vec<(ScreenTri, bool)>,
    pending_gpu_shadow: Vec<GpuShadow>,
    blob_softness: Option<u8>,
    /// Stereoscopic 3D (issue #63): the recording of a stereo frame's top
    /// screen, and the state its replays start from (boxed: the shadows'
    /// receivers are ~1.3 KB).
    stereo: Stereo,
    stereo_start: Box<TopState>,
}

/// The renderer state a stereo frame's top-screen calls change: what each
/// eye's replay starts from.
#[derive(Clone, Copy)]
struct TopState {
    camera: Camera3,
    light: Light,
    locals: LightList,
    tex_filter: TexFilter,
    water: WaterState,
    shadows: ShadowFrame,
}

/// A planar shadow the GPU T&L draws: the caster's mesh flattened by its
/// uniforms, and its receiver's quad on screen (the stencil mark that cuts
/// it to the receiver; `None` for an endless one).
struct GpuShadow {
    mesh: *mut c_void,
    uniforms: [f32; GPU_UNIFORM_FLOATS],
    mark: Option<([ScreenTri; 7], usize)>,
}

/// `trino_3d_material` flags of a run: bit 8 water (ADR 0015), bit 14
/// additive (`Blend::Add`, ADR 0043 §2).
const MATERIAL_WATER: u32 = 1 << 8;
const MATERIAL_ADD: u32 = 1 << 14;

/// `trino_3d_material` flags of the shadow draws (ADR 0025): bit 9 a
/// shadow, bits 10..12 the stencil's part, bit 13 the blob texture.
const SHADOW: u32 = 1 << 9;
const SHADOW_ONCE: u32 = SHADOW | 1 << 10;
const SHADOW_MARK: u32 = SHADOW | 2 << 10;
const SHADOW_UNMARK: u32 = SHADOW | 4 << 10;
const SHADOW_BLOB: u32 = SHADOW | 1 << 13;

/// GPU memory an unregistered asset held, waiting for the GPU to finish
/// the frames that drew it.
enum Grave {
    Sprite(*mut c_void),
    Mesh(*mut c_void),
}

/// Frames a freed asset waits: `begin_frame` waits for the previous
/// frame's GPU work, so one is enough; two for the display transfer.
const GRAVE_FRAMES: u32 = 2;

/// One queued GPU water draw.
struct GpuWaterDraw {
    mesh: *mut c_void,
    uniforms: [f32; WATER_UNIFORM_FLOATS],
    texture: Option<TexBind>,
    cull: u32,
}

/// Floats of uniforms per GPU water draw (`trino_water_draw`).
const WATER_UNIFORM_FLOATS: usize = 104;

impl N3dsRenderer {
    pub fn new() -> Self {
        N3dsRenderer {
            sprites: BTreeMap::new(),
            meshes: BTreeMap::new(),
            gpu_meshes: BTreeMap::new(),
            gpu_mesh_rejects: BTreeMap::new(),
            gpu_rejects: [0; GpuReject::COUNT],
            last_gpu_rejects: [0; GpuReject::COUNT],
            gpu_on: true,
            wait_us: 0,
            fonts: BTreeMap::new(),
            frame_stats: FrameStats::default(),
            last_stats: FrameStats::default(),
            pending_tris: Vec::new(),
            pending_tex: Vec::new(),
            tex_filter: TexFilter::Bilinear,
            order: Vec::new(),
            verts: Vec::new(),
            sprite_depth: SPRITE_DEPTH_BG,
            screen: 0,
            camera: Camera3::default(),
            tnl_ctx: TnlContext::new(&Camera3::default(), &DEFAULT_LIGHT, SCREEN),
            tnl_scratch: Box::new(TnlScratch::new()),
            light: DEFAULT_LIGHT,
            locals: LightList::EMPTY,
            poses: Vec::new(),
            joint_poses: Default::default(),
            pose_cache: trino_core::render3d::PoseCache::new(Vec::new()),
            // The New 3DS's table when the boot turned its speedup on.
            caps: crate::runtime::hw().caps(),
            water_state: WaterState::NONE,
            pending_water: Vec::new(),
            pending_water_tex: Vec::new(),
            pending_add: Vec::new(),
            pending_add_tex: Vec::new(),
            adding: false,
            gpu_water_meshes: BTreeMap::new(),
            pending_gpu_water: Vec::new(),
            frame_no: 0,
            grave: Vec::new(),
            shadows: Box::new(ShadowFrame::OFF),
            pending_shadow: Vec::new(),
            pending_gpu_shadow: Vec::new(),
            blob_softness: None,
            stereo: Stereo::new(),
            stereo_start: Box::new(TopState {
                camera: Camera3::default(),
                light: DEFAULT_LIGHT,
                locals: LightList::EMPTY,
                tex_filter: TexFilter::Bilinear,
                water: WaterState::NONE,
                shadows: ShadowFrame::OFF,
            }),
        }
    }

    /// Forget a sprite (an unloaded group's): draws of it skip (counted in
    /// `FrameStats::not_loaded`) and its texture is freed
    /// [`GRAVE_FRAMES`] frames on. `false` when it wasn't loaded.
    pub(crate) fn unregister(&mut self, id: u32) -> bool {
        let Some(entry) = self.sprites.remove(&id) else {
            return false;
        };
        self.grave.push((self.frame_no, Grave::Sprite(entry.ptr)));
        true
    }

    /// Forget a mesh and its GPU copies (T&L, water), freed like
    /// [`N3dsRenderer::unregister`]'s sprites.
    pub(crate) fn unregister_mesh(&mut self, id: u32) -> bool {
        if self.meshes.remove(&id).is_none() {
            return false;
        }
        self.pose_cache.clear();
        self.joint_poses.forget(id);
        self.gpu_mesh_rejects.remove(&id);
        let now = self.frame_no;
        let keys: Vec<(u32, u8)> = self
            .gpu_meshes
            .range((id, 0)..=(id, u8::MAX))
            .map(|(k, _)| *k)
            .collect();
        for k in keys {
            if let Some((ptr, _)) = self.gpu_meshes.remove(&k) {
                self.grave.push((now, Grave::Mesh(ptr)));
            }
        }
        if let Some(ptr) = self.gpu_water_meshes.remove(&id)
            && !ptr.is_null()
        {
            self.grave.push((now, Grave::Mesh(ptr)));
        }
        true
    }

    /// Forget a font's glyph table (its atlas is a sprite, unregistered
    /// on its own).
    pub(crate) fn unregister_font(&mut self, id: u32) -> bool {
        self.fonts.remove(&id).is_some()
    }

    /// Free what waited [`GRAVE_FRAMES`] frames. After `trino_frame_begin`,
    /// before any draw of the frame.
    #[cold]
    fn bury(&mut self) {
        let now = self.frame_no;
        self.grave.retain(|(at, g)| {
            if now.wrapping_sub(*at) < GRAVE_FRAMES {
                return true;
            }
            match *g {
                Grave::Sprite(ptr) => unsafe { ffi::trino_sprite_free(ptr) },
                Grave::Mesh(ptr) => unsafe { ffi::trino_gpu_mesh_free(ptr) },
            }
            false
        });
    }

    /// The current screen's size: what the T&L projects to.
    fn screen_px(&self) -> Vec2 {
        if self.screen == 1 { BOTTOM } else { SCREEN }
    }

    /// Rebuild the T&L constants for the camera, light, local lights and
    /// current screen.
    fn rebuild_tnl(&mut self) {
        let f = &self.stereo.frame;
        self.tnl_ctx = TnlContext::new(&self.camera, &self.light, self.screen_px())
            .with_eye(f.eye_shift(self.stereo.eye), f.convergence)
            .with_local_lights(self.locals.as_slice());
    }

    /// The recording, when this top-screen call is to be recorded (a
    /// stereo frame before its replay); else marks the top screen drawn.
    fn recording(&mut self) -> Option<&mut crate::stereo::Recording> {
        if self.screen != 0 {
            return None;
        }
        if self.stereo.recording {
            return Some(&mut self.stereo.rec);
        }
        self.stereo.top_drawn = true;
        None
    }

    /// Like [`recording`](Self::recording) for a state change (no draw).
    fn recording_state(&mut self) -> Option<&mut crate::stereo::Recording> {
        (self.screen == 0 && self.stereo.recording).then_some(&mut self.stereo.rec)
    }

    /// The camera the game set last: a stereo recording holds it in its
    /// commands.
    fn camera_now(&self) -> Camera3 {
        let recorded = (self.screen == 0 && self.stereo.recording)
            .then(|| {
                self.stereo.rec.cmds.iter().rev().find_map(|c| match c {
                    StereoCmd::Camera(c) => Some(*c),
                    _ => None,
                })
            })
            .flatten();
        recorded.unwrap_or(self.camera)
    }

    /// The state the top screen's replays start from.
    fn top_state(&self) -> TopState {
        TopState {
            camera: self.camera,
            light: self.light,
            locals: self.locals,
            tex_filter: self.tex_filter,
            water: self.water_state,
            shadows: *self.shadows,
        }
    }

    /// Draw the recorded top screen once per eye: the left eye into the top
    /// screen's target, the right one into its own (the shim clears it),
    /// each from the state recording began with. The renderer is left in
    /// the state the recording ended with, seen by no eye.
    fn replay_eyes(&mut self) {
        self.stereo.recording = false;
        let rec = core::mem::take(&mut self.stereo.rec);
        let start = *self.stereo_start;
        for eye in [Eye::Left, Eye::Right] {
            if eye == Eye::Right
                && unsafe { ffi::trino_stereo_eye(1, pack_color(self.stereo.clear)) } == 0
            {
                // No VRAM for the right eye: this frame stays one picture.
                self.stereo.frame = StereoFrame::mono(StereoMono::NoScreen);
                break;
            }
            self.camera = start.camera;
            self.light = start.light;
            self.locals = start.locals;
            self.tex_filter = start.tex_filter;
            self.water_state = start.water;
            let stats = self.shadows.stats;
            *self.shadows = start.shadows;
            self.shadows.stats = stats;
            self.sprite_depth = SPRITE_DEPTH_BG;
            self.stereo.depth = LayerDepth::SCREEN;
            self.stereo.eye = eye;
            self.rebuild_tnl();
            trino_core::stereo::replay(self, &rec.cmds, &rec.data());
            self.flush_model_batch();
        }
        self.stereo.eye = Eye::Mono;
        self.stereo.rec = rec;
        self.rebuild_tnl();
    }

    /// Depth-sort (painter tie-break) and rasterize the pending model batch.
    /// Every triangle goes through the citro3d path with a depth per vertex
    /// (from `ScreenTri::z`), so the GPU depth test resolves overlap per
    /// pixel — never citro2d's one-depth-per-triangle `C2D_DrawTriangle`.
    /// Triangles are grouped by texture (painter order within a group), one
    /// `trino_3d_draw` per run.
    fn flush_model_batch(&mut self) {
        trino_core::zone!("batch");
        self.flush_cpu_batch();
        self.flush_shadows();
        self.flush_gpu_water();
        self.flush_water();
        self.flush_additive();
    }

    /// The batch's additive triangles, last (adding commutes: grouped by
    /// texture, no depth order).
    fn flush_additive(&mut self) {
        if self.pending_add.is_empty() {
            return;
        }
        self.frame_stats.tris += self.pending_add.len() as u32;
        self.order.clear();
        for (i, tri) in self.pending_add.iter().enumerate() {
            let group = self.pending_add_tex[i].map_or(0, |t| t.group());
            self.order.push((group, painter_key(tri.depth, i)));
        }
        self.order.sort_unstable();
        let mut run: Option<Option<TexBind>> = None;
        self.verts.clear();
        for k in 0..self.order.len() {
            let i = painter_index(self.order[k].1);
            let tex = self.pending_add_tex[i].filter(|t| self.sprites.contains_key(&t.id));
            if run != Some(tex) {
                if let Some(prev) = run {
                    self.draw_run_with(prev, MATERIAL_ADD);
                }
                run = Some(tex);
            }
            push_tri(&mut self.verts, &self.pending_add[i], tex.is_some());
        }
        if let Some(prev) = run {
            self.draw_run_with(prev, MATERIAL_ADD);
        }
        self.pending_add.clear();
        self.pending_add_tex.clear();
        self.sprite_depth = SPRITE_DEPTH_HUD;
    }

    /// An additive draw (`Blend::Add`): the CPU T&L draws it like any other
    /// (`gpu_check` never takes one), then its triangles move to the
    /// additive bucket.
    fn draw_additive(&mut self, model: ModelId, matrix: &Mat34, params: &ModelParams) {
        let before = self.pending_tris.len();
        self.adding = true;
        self.draw_model_matrix(model, matrix, Material::VertexLit, params);
        self.adding = false;
        let at = before.min(self.pending_tris.len());
        for (k, tri) in self.pending_tris.drain(at..).enumerate() {
            self.pending_add.push(tri);
            let tex = self.pending_tex.get(at + k).copied().flatten();
            self.pending_add_tex.push(tex);
        }
        self.pending_tex.truncate(at);
    }

    /// The batch's shadows, over its opaque 3D: the CPU's (blobs, then
    /// planar shadows drawn once per pixel), far to near, then the GPU
    /// T&L's, each between its receiver's stencil mark and unmark.
    fn flush_shadows(&mut self) {
        if self.pending_shadow.is_empty() && self.pending_gpu_shadow.is_empty() {
            return;
        }
        if let Some(s) = self.shadows.settings()
            && self.blob_softness != Some(s.softness)
            && self.pending_shadow.iter().any(|(_, blob)| *blob)
        {
            let mut texels = [0u8; BLOB_TEXTURE_SIZE * BLOB_TEXTURE_SIZE];
            sh::blob_texels(s.softness, &mut texels);
            unsafe { ffi::trino_shadow_blob(texels.as_ptr(), BLOB_TEXTURE_SIZE as u32) };
            self.blob_softness = Some(s.softness);
        }
        self.frame_stats.tris += self.pending_shadow.len() as u32;
        self.order.clear();
        for (i, (tri, blob)) in self.pending_shadow.iter().enumerate() {
            self.order.push((!*blob as u64, painter_key(tri.depth, i)));
        }
        self.order.sort_unstable();
        let mut run = None;
        self.verts.clear();
        for k in 0..self.order.len() {
            let (tri, blob) = self.pending_shadow[painter_index(self.order[k].1)];
            if run != Some(blob) {
                if let Some(b) = run {
                    self.draw_shadow_run(if b { SHADOW_BLOB } else { SHADOW_ONCE });
                }
                run = Some(blob);
            }
            push_tri(&mut self.verts, &tri, blob);
        }
        if let Some(b) = run {
            self.draw_shadow_run(if b { SHADOW_BLOB } else { SHADOW_ONCE });
        }
        self.pending_shadow.clear();
        for d in core::mem::take(&mut self.pending_gpu_shadow) {
            let stencil = match &d.mark {
                Some((tris, n)) => {
                    for t in &tris[..*n] {
                        push_tri(&mut self.verts, t, false);
                    }
                    self.draw_shadow_run(SHADOW_MARK);
                    3
                }
                None => 1,
            };
            unsafe { ffi::trino_gpu_draw(d.mesh, d.uniforms.as_ptr(), 2 | stencil << 4) };
            if let Some((tris, n)) = &d.mark {
                for t in &tris[..*n] {
                    push_tri(&mut self.verts, t, false);
                }
                self.draw_shadow_run(SHADOW_UNMARK);
            }
        }
        self.sprite_depth = SPRITE_DEPTH_HUD;
    }

    /// The staged vertices as one shadow draw (`flags`: which), the
    /// material back to plain after.
    fn draw_shadow_run(&mut self, flags: u32) {
        if self.verts.is_empty() {
            return;
        }
        let count = (self.verts.len() / VERT_FLOATS) as u32;
        unsafe {
            ffi::trino_3d_material(core::ptr::null_mut(), flags, 0);
            ffi::trino_3d_draw(self.verts.as_ptr(), count, core::ptr::null_mut(), 0);
            ffi::trino_3d_material(core::ptr::null_mut(), 0, 0);
        }
        self.verts.clear();
    }

    /// A caster's shadow into the batch: a blob, or its mesh flattened
    /// onto the receiver: by the GPU T&L when the mesh has a copy there and
    /// the shadow lies wholly past the near plane, else by the CPU's.
    /// Fill the pose cache for a layered draw (issue #136) before its
    /// shadow or its T&L reads it. Out of line: only layered draws pay.
    #[inline(never)]
    #[cfg_attr(target_os = "horizon", optimize(size))]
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
        let mesh = Mesh::from_layout(tmdl, layout)
            .with_poses(&self.poses)
            .with_pose_cache(self.pose_cache.entries());
        let mesh = self.joint_poses.pose(mesh, model.0, params.anim);
        let sphere = sh::caster_sphere(mesh.bounds(), matrix);
        let ctx = &self.tnl_ctx;
        match plan {
            ShadowPlan::None => {}
            ShadowPlan::Blob { radius } => {
                if let Some(b) = self.shadows.blob(ctx, sphere.0, sphere.1, radius) {
                    let mut out = [EMPTY_TRI; 7];
                    let n = sh::blob_tris(ctx, &self.caps, &b, &mut out);
                    if n > 0 {
                        self.shadows.stats.blobs += 1;
                        self.shadows.stats.tris += n as u32;
                        self.pending_shadow
                            .extend(out[..n].iter().map(|t| (*t, true)));
                    }
                }
            }
            ShadowPlan::Planar | ShadowPlan::Map => {
                let Some(d) = self.shadows.planar(ctx, sphere.0, matrix, params) else {
                    return;
                };
                if self.gpu_on
                    && params.anim.is_none()
                    && let Some(&(ptr, tris)) = self.gpu_meshes.get(&(model.0, 0))
                    && let Some(uniforms) =
                        gpu_shadow_uniforms(ctx, &self.caps, &self.shadows, sphere, &d)
                {
                    let mark = self.shadows.receiver_quad(&d).map(|q| {
                        let mut out = [EMPTY_TRI; 7];
                        let n = sh::blob_tris(ctx, &self.caps, &q, &mut out);
                        (out, n)
                    });
                    // A receiver wholly off screen: nothing to land on.
                    if mark.is_some_and(|(_, n)| n == 0) {
                        return;
                    }
                    self.pending_gpu_shadow.push(GpuShadow {
                        mesh: ptr,
                        uniforms,
                        mark,
                    });
                    self.shadows.stats.planar += 1;
                    self.shadows.stats.tris += tris;
                    self.frame_stats.tris += tris;
                    self.frame_stats.tnl.add(&TnlStats {
                        gpu_draws: 1,
                        gpu_tris: tris,
                        ..TnlStats::default()
                    });
                    return;
                }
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
                    &mut |t| pending.push((t, false)),
                );
                self.frame_stats.tnl.add(&tnl);
                let added = self.pending_shadow.len() - before;
                if added > 0 {
                    self.shadows.stats.planar += 1;
                    self.shadows.stats.tris += added as u32;
                }
            }
        }
    }

    /// The batch's GPU water surfaces (`water.v.pica`).
    fn flush_gpu_water(&mut self) {
        for d in core::mem::take(&mut self.pending_gpu_water) {
            let sheet = match d
                .texture
                .and_then(|t| self.sprites.get(&t.id).map(|e| (e.ptr, t)))
            {
                Some((ptr, t)) => {
                    let detail = t
                        .detail
                        .and_then(|dt| self.sprites.get(&dt.sprite.0).map(|e| (e.ptr, dt)));
                    let flags = ((t.filter == TexFilter::Point) as u32) << 1
                        | detail.map_or(0, |(_, dt)| (dt.scale_log2 as u32) << 4)
                        | 1 << 8;
                    let dptr = detail.map_or(core::ptr::null_mut(), |(p, _)| p);
                    unsafe { ffi::trino_3d_material(dptr, flags, 0) };
                    ptr
                }
                None => {
                    unsafe { ffi::trino_3d_material(core::ptr::null_mut(), 1 << 8, 0) };
                    core::ptr::null_mut()
                }
            };
            unsafe { ffi::trino_water_draw(d.mesh, d.uniforms.as_ptr(), sheet, d.cull) };
            self.sprite_depth = SPRITE_DEPTH_HUD;
        }
    }

    /// The batch's water, last: far to near, one `trino_3d_draw` per
    /// surface (water material: blended, depth tested, not written).
    fn flush_water(&mut self) {
        if self.pending_water.is_empty() {
            return;
        }
        self.frame_stats.tris += self.pending_water.len() as u32;
        self.order.clear();
        for (i, tri) in self.pending_water.iter().enumerate() {
            let group = self.pending_water_tex[i].map_or(0, |t| t.group());
            self.order.push((group, painter_key(tri.depth, i)));
        }
        self.order.sort_unstable();
        let mut run: Option<Option<TexBind>> = None;
        self.verts.clear();
        for k in 0..self.order.len() {
            let i = painter_index(self.order[k].1);
            let tex = self.pending_water_tex[i].filter(|t| self.sprites.contains_key(&t.id));
            if run != Some(tex) {
                if let Some(prev) = run {
                    self.draw_run_with(prev, MATERIAL_WATER);
                }
                run = Some(tex);
            }
            push_tri(&mut self.verts, &self.pending_water[i], tex.is_some());
        }
        if let Some(prev) = run {
            self.draw_run_with(prev, MATERIAL_WATER);
        }
        self.pending_water.clear();
        self.pending_water_tex.clear();
        self.sprite_depth = SPRITE_DEPTH_HUD;
    }

    /// The CPU-tessellated part of the batch (not the water).
    fn flush_cpu_batch(&mut self) {
        if self.pending_tris.is_empty() {
            return;
        }
        self.frame_stats.tris += self.pending_tris.len() as u32;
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
        trino_core::zone!("submit");
        let mut run: Option<TexBind> = None;
        self.verts.clear();
        for k in 0..self.order.len() {
            let i = painter_index(self.order[k].1);
            // A texture that never loaded draws untextured.
            let tex = self
                .pending_tex
                .get(i)
                .copied()
                .flatten()
                .filter(|t| self.sprites.contains_key(&t.id));
            if tex != run {
                self.draw_run(run);
                run = tex;
            }
            push_tri(&mut self.verts, &self.pending_tris[i], tex.is_some());
        }
        self.draw_run(run);
        self.pending_tris.clear();
        self.pending_tex.clear();
        // Sprites after the 3D (HUD) sit above the 3D band.
        self.sprite_depth = SPRITE_DEPTH_HUD;
    }

    /// Hand the staged vertices to the shim as one citro3d draw.
    fn draw_run(&mut self, tex: Option<TexBind>) {
        self.draw_run_with(tex, 0);
    }

    /// [`Self::draw_run`], as water (`water`: ADR 0015's material) or not.
    /// The material is set for every run, so water never leaks into the
    /// next draw.
    fn draw_run_with(&mut self, tex: Option<TexBind>, material: u32) {
        if self.verts.is_empty() {
            return;
        }
        let water_bit = material;
        let (sheet, clamp) = match tex.and_then(|t| self.sprites.get(&t.id).map(|e| (e, t))) {
            Some((entry, t)) => {
                let detail = t
                    .detail
                    .and_then(|d| self.sprites.get(&d.sprite.0).map(|e| (e.ptr, d)));
                let flags = ((t.filter == TexFilter::Point) as u32) << 1
                    | detail.map_or(0, |(_, d)| (d.scale_log2 as u32) << 4)
                    | water_bit;
                let dptr = detail.map_or(core::ptr::null_mut(), |(p, _)| p);
                let [u, v] = t.water.unwrap_or([0, 0]);
                unsafe { ffi::trino_3d_material(dptr, flags, (u as u32) << 16 | v as u32) };
                (
                    entry.ptr,
                    match t.wrap {
                        TexWrap::Repeat => 0,
                        TexWrap::Cutout => 1,
                        TexWrap::Clamp => 2,
                    },
                )
            }
            None => {
                unsafe { ffi::trino_3d_material(core::ptr::null_mut(), water_bit, 0) };
                (core::ptr::null_mut(), 0)
            }
        };
        let count = (self.verts.len() / VERT_FLOATS) as u32;
        unsafe { ffi::trino_3d_draw(self.verts.as_ptr(), count, sheet, clamp) }
        self.verts.clear();
    }

    /// Test hook: print the top screen over the debug channel as
    /// `TRINO_FBR:` hex rows — `cargo xtask test 3ds` turns them into
    /// `target/3ds/castle64_hub.png` and checks it against the golden. Draw
    /// the frame a few times first (the LCD is double-buffered).
    pub fn dump_framebuffer(&mut self) {
        unsafe { ffi::trino_debug_fb_dump(0) }
    }

    /// The touch screen, the same way (the next golden after the top's).
    pub fn dump_framebuffer_bottom(&mut self) {
        unsafe { ffi::trino_debug_fb_dump(1) }
    }

    /// Register a `C2D_SpriteSheet` loaded from the RomFS under a stable
    /// handle.
    pub(crate) fn register(&mut self, id: u32, ptr: *mut c_void) {
        self.sprites.insert(id, SpriteEntry { ptr });
    }

    /// Record the texture of the `added` triangles appended at `before`
    /// (the tag list is only materialized once a textured draw joins).
    fn tag_pending(&mut self, before: usize, added: usize, key: Option<TexBind>) {
        if key.is_some() || !self.pending_tex.is_empty() {
            self.pending_tex.resize(before, None);
            self.pending_tex.extend(core::iter::repeat_n(key, added));
        }
    }

    /// Register a TMDL mesh blob under a stable handle.
    pub(crate) fn register_mesh(&mut self, id: u32, tmdl: Vec<u8>) {
        let Ok(mesh) = Mesh::from_tmdl(&tmdl) else {
            return;
        };
        let check = gpu_mesh_check(&mesh);
        if check.is_ok() {
            // A model with submeshes has a GPU copy per submesh (slots
            // 1..), each with just the vertices its triangles use; one
            // without, the whole mesh (slot 0).
            let slots = match mesh.submesh_count() {
                0 => 0..=0,
                n => 1..=n as u8,
            };
            for slot in slots {
                let part = mesh.with_submesh(slot);
                let (verts, idx) = if slot == 0 {
                    gpu_mesh_data(&part, None)
                } else {
                    let used = used_vertices(&part);
                    gpu_mesh_data(&part, Some(&used))
                };
                let vertex_count = (verts.len() / GPU_VERTEX_BYTES) as u32;
                let ptr = unsafe {
                    ffi::trino_gpu_mesh(
                        verts.as_ptr(),
                        vertex_count,
                        idx.as_ptr(),
                        idx.len() as u32,
                    )
                };
                if ptr.is_null() {
                    // Linear memory is short: this mesh keeps the CPU path.
                    crate::runtime::log(&alloc::format!(
                        "TRINO_WARN: no linear memory for the GPU copy of model {id:08x} \
                         ({} vertices): CPU T&L\n",
                        part.vertex_count
                    ));
                    self.gpu_mesh_rejects.insert(id, GpuReject::NoGpuMemory);
                } else {
                    self.gpu_meshes
                        .insert((id, slot), (ptr, (part.index_count / 3) as u32));
                }
            }
        } else if let Err(r) = check {
            self.gpu_mesh_rejects.insert(id, r);
        }
        let layout = mesh.layout(&tmdl);
        self.meshes.insert(id, (tmdl, layout));
        self.pose_cache.clear();
        self.joint_poses.forget(id);
    }

    /// **Test hook**: the 3D slider at `slider` (0..=1) in place of the
    /// hardware's, for games that leave it to the player (`None`: the
    /// hardware's again). The self-test times castle64 in stereo with it.
    pub fn set_stereo_slider_override(&mut self, slider: Option<f32>) {
        self.stereo.slider_override = slider.map(|s| s.clamp(0.0, 1.0));
    }

    /// The time `begin_frame` waited (GPU and vsync) since the last call:
    /// frame time minus it is the ARM11's own work.
    pub fn take_wait_us(&mut self) -> u32 {
        core::mem::take(&mut self.wait_us)
    }

    /// GPU T&L for the draws that can take it (on by default). Off, every
    /// draw runs the CPU's software T&L: the reference the self-test
    /// compares the GPU path with.
    pub fn set_gpu_tnl(&mut self, on: bool) {
        self.flush_model_batch();
        self.gpu_on = on;
    }

    /// The last frame's model draws left on the CPU T&L path, by reason
    /// ([`GpuReject::index`]; all zero with the GPU path off).
    pub fn gpu_rejects(&self) -> [u16; GpuReject::COUNT] {
        self.last_gpu_rejects
    }

    /// The GPU T&L draw of `model` if this draw may take that path: the
    /// shim's mesh, its triangles, the uniforms and the cull flag; else why
    /// not.
    fn gpu_plan(
        &self,
        model: ModelId,
        slot: u8,
        mesh: &Mesh,
        matrix: &Mat34,
        params: &ModelParams,
    ) -> Result<(*mut c_void, u32, [f32; GPU_UNIFORM_FLOATS], u32), GpuReject> {
        let Some(&(ptr, tris)) = self.gpu_meshes.get(&(model.0, slot)) else {
            return Err(self
                .gpu_mesh_rejects
                .get(&model.0)
                .copied()
                .unwrap_or(GpuReject::Empty));
        };
        let mv = self.tnl_ctx.projection().0.mul(matrix);
        let d = gpu_check_mv(&self.tnl_ctx, mesh, matrix, &mv, params)?;
        let s = gpu_screen_matrix(&self.tnl_ctx, &mv);
        // The CPU path's depth band (`band_depth`) of the z-buffer depth
        // row, times the view depth like the rest.
        let (b, k) = (TRI_DEPTH_BASE + TRI_DEPTH_RANGE, TRI_DEPTH_RANGE);
        let band: [f32; 4] = core::array::from_fn(|j| b * s[3][j] - k * s[2][j]);
        let mut u = [0.0f32; GPU_UNIFORM_FLOATS];
        for (r, row) in [s[0], s[1], band, s[3]].iter().enumerate() {
            u[r * 4..r * 4 + 4].copy_from_slice(row);
        }
        u[16..19].copy_from_slice(&[d.light.x, d.light.y, d.light.z]);
        u[20..23].copy_from_slice(&d.ambient);
        u[24..27].copy_from_slice(&d.diffuse);
        u[28..32].copy_from_slice(&d.tint);
        u[32..35].copy_from_slice(&d.emissive);
        u[36..40].copy_from_slice(&d.fog);
        u[40..43].copy_from_slice(&d.fog_color);
        Ok((ptr, tris, u, d.cull_back as u32))
    }

    /// Register a font's glyph table (its atlas is the sprite `id`).
    pub(crate) fn register_font(&mut self, id: u32, table: Vec<u8>) {
        if let Ok(font) = BitmapFont::parse(&table) {
            let index = GlyphIndex::build(&font);
            let table = table.into_boxed_slice();
            self.fonts.insert(id, Rc::new(FontEntry { table, index }));
        }
    }
}

impl Default for N3dsRenderer {
    fn default() -> Self {
        Self::new()
    }
}

/// The vertices of `mesh`'s triangles, in first-use order: what a GPU copy
/// of one submesh holds (a copy of every vertex per submesh would multiply
/// the model's linear memory by its submeshes).
fn used_vertices(mesh: &Mesh) -> Vec<u16> {
    let mut seen = alloc::vec![false; mesh.vertex_count];
    let mut used = Vec::new();
    for i in 0..mesh.index_count {
        let v = mesh.index(i);
        if !core::mem::replace(&mut seen[v as usize], true) {
            used.push(v);
        }
    }
    used
}

/// A GPU T&L copy's vertex and index bytes ([`GPU_VERTEX_BYTES`] a vertex:
/// position, normal, color): every vertex of `mesh` with its indices as
/// they are, or (`used` from [`used_vertices`]) only those, the indices
/// renumbered to them.
fn gpu_mesh_data(mesh: &Mesh, used: Option<&[u16]>) -> (Vec<u8>, Vec<u16>) {
    let count = used.map_or(mesh.vertex_count, <[u16]>::len);
    let mut verts = Vec::with_capacity(count * GPU_VERTEX_BYTES);
    for k in 0..count {
        let i = used.map_or(k, |u| u[k] as usize);
        let (p, n, c) = (mesh.position(i), mesh.normal(i), mesh.color(i));
        for f in [p.x, p.y, p.z, n.x, n.y, n.z] {
            verts.extend_from_slice(&f.to_ne_bytes());
        }
        verts.extend_from_slice(&[c.r, c.g, c.b, c.a]);
    }
    let idx = match used {
        None => (0..mesh.index_count).map(|i| mesh.index(i)).collect(),
        Some(u) => {
            let mut at = alloc::vec![0u16; mesh.vertex_count];
            for (k, &v) in u.iter().enumerate() {
                at[v as usize] = k as u16;
            }
            (0..mesh.index_count)
                .map(|i| at[mesh.index(i) as usize])
                .collect()
        }
    };
    (verts, idx)
}

/// Copy a water mesh for `trino_water_draw` (24-byte vertices: position,
/// UV, color); null when linear memory is short.
fn upload_water_mesh(mesh: &Mesh) -> *mut c_void {
    let mut verts = Vec::with_capacity(mesh.vertex_count * 24);
    for i in 0..mesh.vertex_count {
        let (p, c) = (mesh.position(i), mesh.color(i));
        let uv = if mesh.has_uvs() {
            mesh.uv(i)
        } else {
            Vec2::ZERO
        };
        for f in [p.x, p.y, p.z, uv.x, uv.y] {
            verts.extend_from_slice(&f.to_ne_bytes());
        }
        verts.extend_from_slice(&[c.r, c.g, c.b, c.a]);
    }
    let idx: Vec<u16> = (0..mesh.index_count).map(|i| mesh.index(i)).collect();
    unsafe {
        ffi::trino_water_mesh(
            verts.as_ptr(),
            mesh.vertex_count as u32,
            idx.as_ptr(),
            idx.len() as u32,
        )
    }
}

/// [`GpuWater`] as `trino_water_draw`'s floats: the world-to-screen
/// matrix with the CPU path's depth band (as `gpu_plan` builds it), the
/// model rows, then the vectors in `water.v.pica`'s order.
fn water_uniforms(u: &GpuWater) -> [f32; WATER_UNIFORM_FLOATS] {
    let s = u.screen;
    let (b, k) = (TRI_DEPTH_BASE + TRI_DEPTH_RANGE, TRI_DEPTH_RANGE);
    let band: [f32; 4] = core::array::from_fn(|j| b * s[3][j] - k * s[2][j]);
    let mut out = [0.0f32; WATER_UNIFORM_FLOATS];
    let rows = [s[0], s[1], band, s[3], u.model[0], u.model[1], u.model[2]];
    let vecs = [
        u.wdir,
        u.wk,
        u.wamp,
        u.rx,
        u.rz,
        u.rrad,
        u.rstr,
        u.light,
        u.ambient,
        u.diffuse,
        u.tint,
        u.emissive,
        u.eye,
        u.sky,
        u.glint,
        u.fog,
        u.fog_color,
        u.scroll,
        u.detail_offset,
    ];
    for (i, v) in rows.iter().chain(vecs.iter()).enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(v);
    }
    out
}

/// The GPU T&L uniforms of planar shadow `d` (a caster in `sphere`): the
/// flattened mesh to the screen, its depth band moved the core's few depth
/// steps toward the camera ([`sh::shadow_z`]: a constant for the 3DS's
/// fixed-point depth), unlit in the shadow color, fogged. `None` when the
/// shadow crosses the near plane or is off screen: the CPU path clips it.
fn gpu_shadow_uniforms(
    ctx: &TnlContext,
    caps: &Caps,
    frame: &ShadowFrame,
    sphere: (Vec3, f32),
    d: &PlanarDraw,
) -> Option<[f32; GPU_UNIFORM_FLOATS]> {
    let (c, r) = frame.planar_bounds(ctx, sphere, d);
    if ctx.view_point(c).z - r <= ctx.near() || !ctx.sphere_visible(c, r) {
        return None;
    }
    let mv = ctx.projection().0.mul(&d.matrix);
    let s = gpu_screen_matrix(ctx, &mv);
    let off = SHADOW_Z_STEPS * caps.depth_step(0.0);
    let (b, k) = (
        TRI_DEPTH_BASE + TRI_DEPTH_RANGE * (1.0 + off),
        TRI_DEPTH_RANGE,
    );
    let band: [f32; 4] = core::array::from_fn(|j| b * s[3][j] - k * s[2][j]);
    let mut u = [0.0f32; GPU_UNIFORM_FLOATS];
    for (i, row) in [s[0], s[1], band, s[3]].iter().enumerate() {
        u[i * 4..i * 4 + 4].copy_from_slice(row);
    }
    let f = |c: u8| c as f32 / 255.0;
    let (t, e) = (d.params.tint, d.params.emissive);
    // Unlit: the color is the emissive, the alpha the tint's.
    u[20..23].copy_from_slice(&[1.0; 3]);
    u[28..32].copy_from_slice(&[f(t.r), f(t.g), f(t.b), f(t.a)]);
    u[32..35].copy_from_slice(&[f(e.r), f(e.g), f(e.b)]);
    let fog = ctx.light().fog;
    if fog.enabled() {
        let k = 1.0 / (fog.far - fog.near);
        let mut row: [f32; 4] = core::array::from_fn(|j| mv.m[2][j] * k);
        row[3] -= fog.near * k;
        u[36..40].copy_from_slice(&row);
        u[40..43].copy_from_slice(&[f(fog.color.r), f(fog.color.g), f(fog.color.b)]);
    }
    Some(u)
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

/// Normalized depth (0 near .. 1 far) -> nearness inside the 3D band.
fn band_depth(z: f32) -> f32 {
    TRI_DEPTH_BASE + TRI_DEPTH_RANGE * (1.0 - z).clamp(0.0, 1.0)
}

/// Floats per vertex in the `trino_3d_draw` layout.
const VERT_FLOATS: usize = 10;

/// Append one triangle in the `trino_3d_draw` layout: per vertex x, y,
/// depth (per vertex — the point of the citro3d path), w, u, v, r, g, b, a.
/// Untextured triangles pass w = 1: colors then interpolate screen-linearly,
/// like the PC and N64 rasterizers (and citro2d before); textured ones pass
/// the view depth for perspective-correct UVs.
fn push_tri(out: &mut Vec<f32>, tri: &ScreenTri, textured: bool) {
    for i in 0..3 {
        let c = tri.colors[i];
        out.extend_from_slice(&[
            tri.pts[i].x,
            tri.pts[i].y,
            band_depth(tri.z[i]),
            if textured { tri.w[i] } else { 1.0 },
            tri.uv[i].x,
            tri.uv[i].y,
            c.r as f32 / 255.0,
            c.g as f32 / 255.0,
            c.b as f32 / 255.0,
            c.a as f32 / 255.0,
        ]);
    }
}

fn pack_color(c: Color) -> u32 {
    ((c.r as u32) << 24) | ((c.g as u32) << 16) | ((c.b as u32) << 8) | c.a as u32
}

impl Renderer for N3dsRenderer {
    fn caps(&self) -> &Caps {
        &self.caps
    }

    fn begin_frame(&mut self, clear: Color) {
        let now = crate::runtime::now_us();
        let interval = self.stereo.last_begin.map(|t| now.wrapping_sub(t));
        self.stereo.last_begin = Some(now);
        self.stereo.begin(clear, interval);
        self.sprite_depth = SPRITE_DEPTH_BG;
        self.frame_stats = FrameStats::default();
        self.shadows.clear();
        self.pending_shadow.clear();
        self.pending_gpu_shadow.clear();
        self.water_state = WaterState::NONE;
        // The last frame may have ended on the touch screen (project to the
        // top again) or with local lights (cleared every frame).
        let was_bottom = self.screen != 0;
        self.screen = 0;
        self.poses.clear();
        self.joint_poses.begin_frame();
        self.pose_cache.begin_frame();
        let had_lights = self.locals.set(&[], 0);
        if was_bottom || had_lights {
            self.rebuild_tnl();
        }
        trino_core::trace::frame_mark(self.frame_no.wrapping_add(1));
        let t0 = crate::runtime::now_us();
        trino_core::zone!("begin");
        unsafe { ffi::trino_frame_begin(pack_color(clear)) }
        self.wait_us = self
            .wait_us
            .wrapping_add(crate::runtime::now_us().wrapping_sub(t0));
        self.frame_no = self.frame_no.wrapping_add(1);
        if !self.grave.is_empty() {
            self.bury();
        }
    }

    fn second_screen(&self) -> Option<Vec2> {
        Some(BOTTOM)
    }

    fn set_screen(&mut self, screen: u8) {
        // The top screen first, then the touch screen, once per frame
        // (like the PC backend, which renders the top on the switch).
        if screen == 1 && self.screen == 0 {
            if self.stereo.recording {
                self.replay_eyes();
            }
            self.flush_model_batch();
            self.screen = 1;
            // A fresh scene: 2D depth starts over on the other screen, and
            // 3D projects to its size (the shim swaps the projection).
            self.sprite_depth = SPRITE_DEPTH_BG;
            self.rebuild_tnl();
            unsafe { ffi::trino_set_screen(1) }
        }
    }

    fn screen(&self) -> Screen {
        if self.screen == 1 {
            Screen::Bottom
        } else {
            Screen::Top
        }
    }

    fn fill_rect(&mut self, rect: trino_core::Rect, color: Color) {
        if let Some(r) = self.recording() {
            r.push(StereoCmd::Rect { rect, color });
            return;
        }
        let dx = self.stereo.shift_2d();
        self.flush_model_batch();
        trino_core::zone!("2d");
        self.frame_stats.sprites += 1;
        let f = ffi::TrinoFill {
            x: rect.pos.x + dx,
            y: rect.pos.y,
            w: rect.size.x,
            h: rect.size.y,
            depth: self.sprite_depth,
            color: pack_color(color),
        };
        unsafe { ffi::trino_fill_rect(&f) }
    }

    fn draw_sprite(&mut self, sprite: SpriteId, pos: Vec2, params: &SpriteParams) {
        if let Some(r) = self.recording() {
            r.push(StereoCmd::Sprite {
                sprite,
                pos,
                params: *params,
            });
            return;
        }
        let pos = Vec2::new(pos.x + self.stereo.shift_2d(), pos.y);
        self.flush_model_batch();
        trino_core::zone!("2d");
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
            depth: self.sprite_depth,
            src_x,
            src_y,
            src_w,
            src_h,
        };
        unsafe { ffi::trino_sprite_blit(entry.ptr, &blit) }
    }

    fn camera_eye(&self) -> Option<trino_core::Vec3> {
        Some(self.camera_now().eye)
    }

    fn lod_view(&self) -> f32 {
        // (Both screens have as many lines.)
        trino_core::scene::lod_view(SCREEN.y, self.camera_now().fov_y)
    }

    fn set_camera(&mut self, camera: &Camera3) {
        if let Some(r) = self.recording_state() {
            r.push(StereoCmd::Camera(*camera));
            return;
        }
        self.flush_model_batch();
        self.camera = *camera;
        self.rebuild_tnl();
    }

    fn set_light(&mut self, light: &Light) {
        if let Some(r) = self.recording_state() {
            r.push(StereoCmd::Light(*light));
            return;
        }
        // Lighting is resolved into vertex colors at tessellation time, so
        // a change needs no batch flush.
        self.light = *light;
        self.rebuild_tnl();
    }

    fn set_texture_filter(&mut self, filter: TexFilter) {
        if let Some(r) = self.recording_state() {
            r.push(StereoCmd::Filter(filter));
            return;
        }
        self.tex_filter = match filter {
            TexFilter::Default => TexFilter::Bilinear,
            f => f,
        };
    }

    fn push_pose(&mut self, pose: &trino_core::anim::AnimPose) -> trino_core::AnimRef {
        // (The slots from `AnimRef::JOINTS` up name the other table's.)
        let len = match self.poses.len() {
            n if n + 1 < trino_core::AnimRef::JOINTS as usize => n,
            _ => usize::MAX,
        };
        let (a, entry) = pose.table_entry(self.caps.anim_layers, len);
        if let Some(e) = entry {
            self.poses.push(e);
        }
        a
    }

    fn push_joint_pose(
        &mut self,
        model: ModelId,
        joints: &[Mat34],
        bounds: Option<(Vec3, Vec3)>,
    ) -> Option<trino_core::AnimRef> {
        let (tmdl, layout) = self.meshes.get(&model.0)?;
        let mesh = Mesh::from_layout(tmdl, layout);
        self.joint_poses.push(model.0, &mesh, joints, bounds)
    }

    fn pose_joints(&self, model: ModelId, anim: &trino_core::AnimRef, out: &mut [Mat34]) -> usize {
        let Some((tmdl, layout)) = self.meshes.get(&model.0) else {
            return 0;
        };
        let mesh = Mesh::from_layout(tmdl, layout)
            .with_poses(&self.poses)
            .with_pose_cache(self.pose_cache.entries());
        self.joint_poses
            .pose(mesh, model.0, Some(*anim))
            .pose_world(Some(*anim), out)
    }

    fn inspect_model(&self, model: ModelId, f: &mut dyn FnMut(&Mesh<'_>)) -> bool {
        let Some((tmdl, layout)) = self.meshes.get(&model.0) else {
            return false;
        };
        f(&Mesh::from_layout(tmdl, layout).with_markers(tmdl));
        true
    }

    fn set_local_lights(&mut self, lights: &[LocalLight]) {
        if let Some(r) = self.recording_state() {
            let s = r.lights(lights);
            r.push(StereoCmd::LocalLights(s));
            return;
        }
        // Per vertex, like the global light: no flush.
        if self.locals.set(lights, self.caps.max_local_lights) {
            self.rebuild_tnl();
        }
    }

    fn set_water(&mut self, time: f32, ripples: &[Ripple]) {
        if let Some(r) = self.recording_state() {
            let s = r.ripples(ripples);
            r.push(StereoCmd::Water { time, ripples: s });
            return;
        }
        self.water_state = WaterState::new(time, ripples, self.caps.max_ripples);
    }

    fn set_shadows(&mut self, settings: Option<&ShadowSettings>) {
        if let Some(r) = self.recording_state() {
            r.push(StereoCmd::Shadows(settings.copied()));
            return;
        }
        self.shadows.set(settings, &self.caps, ShadowTier::Map);
    }

    fn set_shadow_receivers(&mut self, planes: &[ShadowPlane]) {
        if let Some(r) = self.recording_state() {
            let s = r.planes(planes);
            r.push(StereoCmd::Receivers(s));
            return;
        }
        self.shadows.set_receivers(planes);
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
        if let Some(r) = self.recording() {
            r.push(StereoCmd::Model {
                model,
                matrix: *matrix,
                material,
                params: *params,
            });
            return;
        }
        trino_core::zone!("draw");
        if params.blend == Blend::Add && params.water.is_none() && !self.adding {
            self.draw_additive(model, matrix, params);
            return;
        }
        if params.anim.is_some_and(|a| a.pose != 0) {
            self.prepare_pose(model, params);
        }
        // A model with submeshes drawn whole is one batch per submesh, each
        // with its own baked texture (ADR 0059); its shadow is the whole
        // model's, cast once.
        if params.submesh == 0
            && let Some(n) = self
                .meshes
                .get(&model.0)
                .map(|(_, l)| l.submesh_count())
                .filter(|&n| n > 0)
        {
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
            return;
        }
        if params.shadow.casts() {
            self.cast_shadow(model, matrix, params);
        }
        let Some((tmdl, layout)) = self.meshes.get(&model.0) else {
            self.frame_stats.not_loaded += 1;
            return;
        };
        let slot = layout.submesh_slot(params.submesh);
        let mesh = Mesh::from_layout(tmdl, layout)
            .with_submesh(params.submesh)
            .with_poses(&self.poses)
            .with_pose_cache(self.pose_cache.entries());
        let mesh = self.joint_poses.pose(mesh, model.0, params.anim);
        if params.submesh != 0 && mesh.index_count == 0 {
            return; // a submesh the model does not have
        }
        self.frame_stats.models += 1;
        let plan = match self.gpu_on {
            true => match self.gpu_plan(model, slot, &mesh, matrix, params) {
                Ok(plan) => Some(plan),
                Err(r) => {
                    let n = &mut self.gpu_rejects[r.index()];
                    *n = n.saturating_add(1);
                    None
                }
            },
            false => None,
        };
        if let Some((ptr, tris, u, cull)) = plan {
            unsafe { ffi::trino_gpu_draw(ptr, u.as_ptr(), cull) };
            self.frame_stats.tris += tris;
            self.frame_stats.tnl.add(&TnlStats {
                gpu_draws: 1,
                gpu_tris: tris,
                ..TnlStats::default()
            });
            // Sprites after 3D (the HUD) sit above the 3D band.
            self.sprite_depth = SPRITE_DEPTH_HUD;
            return;
        }
        let texture = mesh
            .texture_for(params)
            .filter(|t| self.sprites.contains_key(&t.0));
        if let Some(w) = params.water {
            // Water: on the GPU's water program when it can take it (the
            // ripple rings stay on the CPU), else displaced, shaded and
            // ringed by the CPU T&L; drawn with the batch's water (after
            // the rest, blended).
            let ctx = self.tnl_ctx.with_water(&self.water_state);
            let time = self.water_state.time;
            let bind =
                texture.map(|t| TexBind::model(t.0, params, self.tex_filter).with_water(&w, time));
            let scale = bind
                .and_then(|t| t.detail)
                .filter(|d| self.sprites.contains_key(&d.sprite.0))
                .map_or(1.0, |d| d.scale());
            // The water mesh copy is the whole model's: a submesh of one
            // takes the CPU's water.
            let plan = match self.gpu_on && slot == 0 {
                true => gpu_water(&ctx, &mesh, matrix, params, scale),
                false => Err(GpuReject::Water),
            };
            let plan = plan.and_then(|u| {
                let ptr = *self
                    .gpu_water_meshes
                    .entry(model.0)
                    .or_insert_with(|| upload_water_mesh(&mesh));
                if ptr.is_null() {
                    Err(GpuReject::NoGpuMemory)
                } else {
                    Ok(GpuWaterDraw {
                        mesh: ptr,
                        uniforms: water_uniforms(&u),
                        texture: bind,
                        cull: u.cull_back as u32,
                    })
                }
            });
            let before = self.pending_water.len();
            let pending = &mut self.pending_water;
            let tnl = match plan {
                Ok(d) => {
                    let tris = (mesh.index_count / 3) as u32;
                    self.pending_gpu_water.push(d);
                    self.frame_stats.tris += tris;
                    let rings = trino_core::render3d::tessellate_ripples(
                        &ctx,
                        &mesh,
                        matrix,
                        params,
                        &mut |tri| pending.push(tri),
                    );
                    let mut s = TnlStats {
                        gpu_draws: 1,
                        gpu_tris: tris,
                        ..TnlStats::default()
                    };
                    s.add(&rings);
                    s
                }
                Err(r) => {
                    if self.gpu_on {
                        let n = &mut self.gpu_rejects[r.index()];
                        *n = n.saturating_add(1);
                    }
                    trino_core::render3d::tessellate_with(
                        &ctx,
                        &mut self.tnl_scratch,
                        &mesh,
                        matrix,
                        params,
                        &mut |tri| pending.push(tri),
                    )
                }
            };
            self.frame_stats.tnl.add(&tnl);
            let added = self.pending_water.len() - before;
            self.pending_water_tex
                .extend(core::iter::repeat_n(bind, added));
            return;
        }
        let before = self.pending_tris.len();
        let pending = &mut self.pending_tris;
        let tnl = trino_core::render3d::tessellate_with(
            &self.tnl_ctx,
            &mut self.tnl_scratch,
            &mesh,
            matrix,
            params,
            &mut |tri| pending.push(tri),
        );
        if !params.uv_scroll.is_none() || params.flags.decal() {
            let offset = params.uv_scroll.offset(self.water_state.time);
            place(&self.caps, params, offset, &mut self.pending_tris[before..]);
        }
        self.frame_stats.tnl.add(&tnl);
        let added = self.pending_tris.len() - before;
        let filter = self.tex_filter;
        self.tag_pending(
            before,
            added,
            texture.map(|t| TexBind::model(t.0, params, filter)),
        );
    }

    fn draw_billboard(&mut self, sprite: SpriteId, pos: Vec3, params: &BillboardParams) {
        if let Some(r) = self.recording() {
            r.push(StereoCmd::Billboard {
                sprite,
                pos,
                params: *params,
            });
            return;
        }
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
        if self.stereo.recording {
            self.replay_eyes();
        }
        self.flush_model_batch();
        self.frame_stats.shadows = self.shadows.stats;
        self.frame_stats.stereo = self.stereo.frame.stats(self.stereo.rec.cmds.len());
        let two = self.stereo.frame.is_stereo();
        if two != self.stereo.shown {
            self.stereo.shown = two;
            unsafe { ffi::trino_stereo_mode(two as u32) }
        }
        self.last_stats = self.frame_stats;
        self.last_gpu_rejects = core::mem::take(&mut self.gpu_rejects);
        if trino_core::trace::ENABLED {
            trace_counters(&self.frame_stats);
        }
        trino_core::zone!("end");
        unsafe { ffi::trino_frame_end() }
    }

    fn draw_text(&mut self, font: FontId, pos: Vec2, text: &str, params: &TextParams) {
        if let Some(r) = self.recording_state() {
            let s = r.text(text);
            r.push(StereoCmd::Text {
                font,
                pos,
                text: s,
                params: *params,
            });
            return;
        }
        let Some(entry) = self.fonts.get(&font.0).cloned() else {
            self.frame_stats.not_loaded += 1;
            return;
        };
        if let Some(parsed) = entry.font() {
            trino_core::text::draw(
                self,
                trino_core::text::atlas_of(font),
                &parsed,
                pos,
                text,
                params,
            );
        }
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
        self.read_screen_pixel(Screen::Top, x, y)
    }

    fn read_screen_pixel(&mut self, screen: Screen, x: u32, y: u32) -> Option<Color> {
        debug_pixel(x, y, screen.index() as u32)
    }

    fn set_stereo(&mut self, stereo: Option<&StereoSettings>) {
        if let Some(s) = stereo.filter(|s| s.enabled) {
            self.stereo.budget_us = s.budget_us;
        }
        if self.screen != 0 || self.stereo.recording {
            // On the touch screen the top is drawn already; a second call
            // while recording keeps the frame as it began.
            return;
        }
        let wants = stereo.is_some_and(|s| s.enabled && s.slider.is_none()) && self.caps.stereo;
        let hw = match (wants, self.stereo.slider_override) {
            (false, _) => 0.0,
            (true, Some(s)) => s,
            (true, None) => (unsafe { ffi::trino_stereo_slider() }) as f32 / 65536.0,
        };
        let mut f =
            StereoFrame::resolve(stereo, self.caps.stereo, hw, self.stereo.governor.allows());
        if f.is_stereo() && self.stereo.top_drawn {
            f = StereoFrame::mono(StereoMono::Late);
        }
        self.stereo.frame = f;
        if f.is_stereo() {
            self.flush_model_batch();
            self.stereo.recording = true;
            *self.stereo_start = self.top_state();
        }
    }

    fn stereo_eye(&self) -> Eye {
        self.stereo.eye
    }

    fn set_layer_depth(&mut self, depth: LayerDepth) {
        if let Some(r) = self.recording_state() {
            r.push(StereoCmd::Depth(depth));
            return;
        }
        self.stereo.depth = depth;
    }

    fn read_eye_pixel(&mut self, eye: Eye, x: u32, y: u32) -> Option<Color> {
        match eye {
            Eye::Right if self.last_stats.stereo.eyes == 2 => debug_pixel(x, y, 2),
            Eye::Right => None,
            _ => debug_pixel(x, y, 0),
        }
    }
}

/// The shim's read-back of a screen pixel (0 top/left eye, 1 touch, 2 the
/// top screen's right eye).
fn debug_pixel(x: u32, y: u32, screen: u32) -> Option<Color> {
    let c = unsafe { ffi::trino_debug_pixel(x, y, screen) };
    (c != 0).then(|| Color::rgba((c >> 24) as u8, (c >> 16) as u8, (c >> 8) as u8, c as u8))
}

/// A frame's counters on the trace (issue #62; `--trace` builds only).
#[inline(never)]
fn trace_counters(stats: &FrameStats) {
    trino_core::trace::counter("draws", stats.models);
    trino_core::trace::counter("tris", stats.tris);
    trino_core::trace::counter("gpu_draws", stats.tnl.gpu_draws);
}
