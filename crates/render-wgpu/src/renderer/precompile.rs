//! Pipeline warm-up (issue #101, ADR 0031): the passes the renderer
//! otherwise builds the first time a frame needs them, built ahead on a
//! pool of worker threads.
//!
//! A job builds one pass's pipelines from cloned handles ([`Inputs`]) and
//! sends the result back; the render thread installs it
//! (`PcRenderer::warm_install`) where the lazy code would have built it, so
//! drawing never depends on whether a warm-up ran. Most passes are families
//! ([`super::family`], issue #417): the job fills every slot, those of the
//! family frames already draw with where there is one. A frame that needs a
//! pass still in flight waits for that job ([`Warmup::wait_for`]); a queued
//! one-pipeline-set pass is taken off the queue and built inline, while a
//! queued family stays, as the frame builds only what it draws.
//!
//! Without threads (the Web) the warm-up is paced (ADR 0113): after a frame
//! is submitted it hands over one pipeline, or one pass that is no family,
//! and the next only once the GPU process is through it. So a frame waits for
//! one of them at most, and [`Warmup::status`] counts what was compiled.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use trino_core::CvdMode;

use super::cvd::CvdKind;
use super::family::{Family, Filler};
use super::{MSAA_SAMPLES, SCENE_PIPES, WATER_PIPES, WaterGpu, scene_pipelines, upscale};
use super::{
    OFFSCREEN_FORMAT, SceneSources, StereoView, ao, atmosphere, blend, cascades, cvd, depth_blit,
    gpu_tnl, lamp_map, linear, post, shadow, shadow_map, stereo, surface, toon,
};
use web_time::Instant;

/// One lazily built pass.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum JobKind {
    /// The single-sampled scene and water pipelines: families the renderer
    /// is made with, their pipelines still to build.
    Scene,
    /// The four scene pipelines at 4× MSAA.
    MsScene,
    /// The blob/planar shadow pipelines at this many samples.
    ShadowPipes(u32),
    /// The SSAO pass (`true`: over the multisampled depth).
    Ao(bool),
    /// The shadow map's light and composite pipelines (`true`: MSAA).
    ShadowMap(bool),
    /// The composite over cascades (ADR 0135): into the post stack's scene
    /// (first `true`), over the multisampled depth (second).
    Cascades(bool, bool),
    /// The cascades' atlas: its light and clear pipelines.
    CascadeAtlas,
    /// The atmosphere's passes (ADR 0048): over the HDR scene (first
    /// `true`) or the 8-bit one, over the multisampled depth (second).
    Atmosphere(bool, bool),
    /// The render-scale upscale + sharpen.
    Upscale,
    /// WebGL2's depth copy by drawing.
    DepthBlit,
    /// A color-vision simulation view, or the players' correction filter.
    Cvd(CvdMode, CvdKind),
    /// The post stack's HDR twins of the scene's pipelines (`true`: at 4×
    /// MSAA; issue #64).
    Hdr(bool),
    /// The GPU T&L path's HDR twin, the path already built.
    HdrGpu(bool),
    /// The post stack's bloom chain and composite.
    Post,
    /// Its two passes for a scaled, sharpened scene.
    PostScaled,
    /// A composing stereo preview (the 3DS profile, issue #63).
    Stereo(StereoView),
    /// The GPU T&L path (with its MSAA twin when [`Inputs::gpu_ms`]).
    GpuTnl,
    /// The GPU T&L path's MSAA twin, the path already built.
    GpuTnlMs,
    /// The per-pixel water's MSAA twin.
    WaterMs,
    /// The linear-light tier's of one kind of frame (ADR 0067, 0084).
    Linear(linear::Variant),
    /// The pass that draws the marked lamps' maps (ADR 0084).
    LampMap,
    /// A part of the linear blend's twins (ADR 0068), over the HDR scene
    /// (first `true`), at 4× MSAA (second).
    Blend(blend::Part, bool, bool),
    /// An effect's composite over a scene of linear light (`true`: over the
    /// multisampled depth).
    Over(Effect, bool),
    /// Toon shading pipelines (issue #400, ADR 0115).
    Toon(toon::Variant),
    /// The draws with maps (ADR 0121).
    Surface(surface::Variant),
}

/// A full-screen effect the post stack's scene goes through.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Effect {
    Ao,
    ShadowMap,
    /// The composite over cascades.
    Cascades,
    Atmosphere,
}

impl JobKind {
    /// Its pipelines draw into the float scene, so they are for one of its
    /// formats ([`Inputs::float`]).
    pub fn over_float(self) -> bool {
        match self {
            JobKind::Hdr(_) | JobKind::HdrGpu(_) | JobKind::Post | JobKind::Over(..) => true,
            JobKind::Atmosphere(hdr, _) | JobKind::Blend(_, hdr, _) => hdr,
            JobKind::Linear(v) => v.hdr,
            JobKind::Toon(v) => v.hdr,
            JobKind::Cascades(hdr, _) => hdr,
            JobKind::Surface(v) => v.hdr,
            // (Named one by one: a new kind has to say.)
            JobKind::Scene
            | JobKind::MsScene
            | JobKind::ShadowPipes(_)
            | JobKind::Ao(_)
            | JobKind::ShadowMap(_)
            | JobKind::CascadeAtlas
            | JobKind::Upscale
            | JobKind::DepthBlit
            | JobKind::Cvd(..)
            | JobKind::Stereo(_)
            | JobKind::GpuTnl
            | JobKind::GpuTnlMs
            | JobKind::WaterMs
            | JobKind::LampMap
            | JobKind::PostScaled => false,
        }
    }

    /// Its pass is made of families, filled one pipeline at a time.
    pub fn families(self) -> bool {
        match self {
            JobKind::Scene
            | JobKind::MsScene
            | JobKind::ShadowPipes(_)
            | JobKind::Hdr(_)
            | JobKind::HdrGpu(_)
            | JobKind::GpuTnl
            | JobKind::GpuTnlMs
            | JobKind::WaterMs
            | JobKind::Linear(_)
            | JobKind::Toon(_)
            | JobKind::Surface(_) => true,
            JobKind::Blend(part, ..) => part != blend::Part::Copies,
            // (Named one by one: a new kind has to say.)
            JobKind::Ao(_)
            | JobKind::ShadowMap(_)
            | JobKind::Cascades(..)
            | JobKind::CascadeAtlas
            | JobKind::Atmosphere(..)
            | JobKind::Upscale
            | JobKind::DepthBlit
            | JobKind::Cvd(..)
            | JobKind::Post
            | JobKind::PostScaled
            | JobKind::Stereo(_)
            | JobKind::LampMap
            | JobKind::Over(..) => false,
        }
    }
}

/// A request behind the one that runs.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Asked {
    pub request: trino_core::PrecompileRequest,
    /// The float scene's format it names; `None`: the frames' when its turn
    /// comes.
    pub float: Option<wgpu::TextureFormat>,
    /// Its second turn, for what builds on the first one's passes: the
    /// float format those are for (another one's have a first turn to come).
    pub again: Option<wgpu::TextureFormat>,
}

/// What a job built.
pub(crate) enum Built {
    MsScene(Family<SCENE_PIPES>),
    ShadowPipes(u32, Box<shadow::ShadowPipes>),
    /// With MSAA, the depth's copy comes along (ADR 0137).
    Ao(bool, Box<ao::AoPass>, Option<ao::DepthCopy>),
    ShadowMap(bool, Box<shadow_map::MapPass>),
    Cascades(Box<shadow_map::CascadeMap>),
    CascadeAtlas(Box<cascades::Atlas>),
    /// For the composite of these samples and color format.
    OverCascades(bool, wgpu::TextureFormat, Box<blend::Over>),
    Atmosphere(bool, bool, Box<atmosphere::AtmosPass>),
    Upscale(Box<upscale::Upscale>),
    DepthBlit(Box<depth_blit::DepthBlit>),
    Cvd(CvdMode, CvdKind, wgpu::RenderPipeline),
    Hdr(bool, Box<post::HdrSet>),
    HdrGpu(bool, Family<{ gpu_tnl::MESH_PIPES }>),
    Post(Box<post::PostPass>),
    PostScaled(Box<post::ScaledPass>),
    Stereo(StereoView, wgpu::RenderPipeline),
    GpuTnl(Box<gpu_tnl::GpuTnl>),
    GpuTnlMs(Family<{ gpu_tnl::MESH_PIPES }>),
    WaterMs(wgpu::BindGroupLayout, Family<WATER_PIPES>),
    Linear(linear::Variant, Box<linear::LinearPipes>),
    LampMap(Box<lamp_map::LampPass>),
    Blend(bool, bool, blend::BuiltPart),
    OverAo(bool, Box<ao::OverAo>),
    OverShadowMap(bool, Box<blend::Over>),
    OverAtmosphere(bool, Box<blend::Over>),
    Toon(toon::Variant, Box<toon::ToonPipes>),
    Surface(surface::Variant, Box<surface::SurfacePipes>),
}

impl Built {
    /// The families in it, empty as built (the workers fill them).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn families(&self) -> Vec<Filler> {
        match self {
            Built::MsScene(p) => vec![p.filler()],
            Built::ShadowPipes(_, p) => vec![p.0.filler()],
            Built::Hdr(_, set) => set.families().into(),
            Built::HdrGpu(_, p) | Built::GpuTnlMs(p) => vec![p.filler()],
            Built::GpuTnl(g) => [false, true]
                .into_iter()
                .filter_map(|ms| g.family(ms).map(Family::filler))
                .collect(),
            Built::WaterMs(_, p) => vec![p.filler()],
            Built::Linear(_, p) => p.families().into(),
            Built::Toon(_, p) => p.families().into(),
            Built::Surface(_, p) => p.families().into(),
            Built::Blend(_, _, part) => part.families(),
            _ => Vec::new(),
        }
    }
}

/// The handles every job builds from, cloned once per request (wgpu
/// handles are reference-counted and `Send + Sync` off the Web).
pub(crate) struct Inputs {
    /// The renderer's cache and counters (the jobs' [`super::pipes`] scope).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub entry: Arc<super::pipes::DeviceEntry>,
    /// Tests only: jobs wait here, already running, until it opens (no
    /// workers on the Web).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub hold: Option<Arc<Hold>>,
    pub device: wgpu::Device,
    pub sources: SceneSources,
    pub webgl2: bool,
    /// Groups 0 and 1 of the GPU T&L layout (globals, 3D texture).
    pub tnl_groups: [wgpu::BindGroupLayout; 3],
    /// Build the GPU T&L path's MSAA twin with it.
    pub gpu_ms: bool,
    /// The GPU T&L path's layout and shader: the built path's, or made by
    /// the first job that needs them.
    pub gpu_source: OnceLock<gpu_tnl::MeshSource>,
    /// The color-vision pass's layout (the pass exists before its jobs run).
    pub cvd_layout: wgpu::PipelineLayout,
    /// The stereo preview pass's layout (made before its jobs run).
    pub stereo_layout: wgpu::PipelineLayout,
    /// Groups 0..2 of the water layout, and its single-sampled group 3.
    pub water_groups: [wgpu::BindGroupLayout; 3],
    pub water_bgl: wgpu::BindGroupLayout,
    /// The adapter renders `Rgba16Float` (the post stack's chain format).
    pub hdr: bool,
    /// The float scene's format these jobs build for.
    pub float: wgpu::TextureFormat,
    /// The linear-light tier's layouts, where the request asks for it.
    pub linear: Option<linear::LinearSource>,
    /// The linear blend's, where the request asks for it.
    pub blend: Option<blend::BlendSource>,
    /// The toon shading layouts, where the request asks for it.
    pub toon: Option<toon::ToonSource>,
    /// The layouts of the draws with maps, where the request asks for them.
    pub surface: Option<surface::SurfaceSource>,
    /// The families the renderer has for a job: it fills those and builds
    /// none. Read by the workers; a paced warm-up asks the renderer.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub existing: Vec<(JobKind, Vec<Filler>)>,
}

impl Inputs {
    fn mesh_source(&self) -> gpu_tnl::MeshSource {
        let [g0, g1, g2] = &self.tnl_groups;
        self.gpu_source
            .get_or_init(|| gpu_tnl::MeshSource::new(&self.device, [g0, g1, g2], self.webgl2))
            .clone()
    }
}

/// Run one job on a worker: fill the families there are, or build the pass
/// and fill it.
#[cfg(not(target_arch = "wasm32"))]
fn run(kind: JobKind, i: &Inputs) -> Option<Built> {
    if let Some((_, families)) = i.existing.iter().find(|(k, _)| *k == kind) {
        super::family::fill(families);
        return None;
    }
    let built = build(kind, i);
    super::family::fill(&built.families());
    Some(built)
}

/// Build one pass, its families empty.
pub(crate) fn build(kind: JobKind, i: &Inputs) -> Built {
    let d = &i.device;
    match kind {
        JobKind::Scene => unreachable!("the renderer is made with these families"),
        JobKind::MsScene => Built::MsScene(scene_pipelines(
            d,
            &i.sources,
            MSAA_SAMPLES,
            OFFSCREEN_FORMAT,
        )),
        JobKind::ShadowPipes(n) => Built::ShadowPipes(
            n,
            Box::new(shadow::ShadowPipes::new(d, &i.sources, n, OFFSCREEN_FORMAT)),
        ),
        JobKind::Ao(ms) => Built::Ao(
            ms,
            Box::new(ao::AoPass::new(d, OFFSCREEN_FORMAT, ms, i.webgl2 && !ms)),
            ms.then(|| ao::DepthCopy::new(d)),
        ),
        JobKind::ShadowMap(ms) => Built::ShadowMap(
            ms,
            Box::new(shadow_map::MapPass::new(
                d,
                &i.tnl_groups[1],
                OFFSCREEN_FORMAT,
                ms,
                i.webgl2 && !ms,
            )),
        ),
        JobKind::Cascades(hdr, ms) => Built::Cascades(Box::new(shadow_map::CascadeMap::new(
            d,
            ms,
            i.webgl2 && !ms,
            if hdr { i.float } else { OFFSCREEN_FORMAT },
        ))),
        JobKind::CascadeAtlas => {
            Built::CascadeAtlas(Box::new(cascades::Atlas::new(d, &i.tnl_groups[1])))
        }
        JobKind::Atmosphere(hdr, ms) => Built::Atmosphere(
            hdr,
            ms,
            Box::new(atmosphere::AtmosPass::new(
                d,
                if hdr { i.float } else { OFFSCREEN_FORMAT },
                ms,
                i.webgl2 && !ms,
                i.hdr,
            )),
        ),
        JobKind::Upscale => Built::Upscale(Box::new(upscale::Upscale::new(d))),
        JobKind::DepthBlit => Built::DepthBlit(Box::new(depth_blit::DepthBlit::new(d))),
        JobKind::Cvd(mode, kind) => Built::Cvd(
            mode,
            kind,
            cvd::build_pipeline_for(d, &i.cvd_layout, mode, kind),
        ),
        JobKind::Hdr(ms) => Built::Hdr(
            ms,
            Box::new(post::build_hdr_set(
                d,
                &i.sources,
                (&i.water_groups, &i.water_bgl),
                ms,
                i.webgl2,
                i.float,
            )),
        ),
        JobKind::HdrGpu(ms) => {
            let samples = if ms { MSAA_SAMPLES } else { 1 };
            let pipes = gpu_tnl::pipelines(d, &i.mesh_source(), samples, i.float);
            Built::HdrGpu(ms, pipes)
        }
        JobKind::Post => Built::Post(Box::new(post::PostPass::new(d, i.hdr.then_some(i.float)))),
        JobKind::PostScaled => Built::PostScaled(Box::new(post::ScaledPass::new(d))),
        JobKind::Stereo(view) => {
            Built::Stereo(view, stereo::build_pipeline(d, &i.stereo_layout, view))
        }
        JobKind::GpuTnl => {
            let mut gpu = gpu_tnl::GpuTnl::new(d, i.mesh_source());
            if i.gpu_ms {
                gpu.ensure_ms(d, MSAA_SAMPLES);
            }
            Built::GpuTnl(Box::new(gpu))
        }
        JobKind::GpuTnlMs => {
            let src = i.mesh_source();
            Built::GpuTnlMs(gpu_tnl::pipelines(d, &src, MSAA_SAMPLES, OFFSCREEN_FORMAT))
        }
        JobKind::WaterMs => {
            let (bgl, pipes) = WaterGpu::ms_pipelines(d, &i.water_groups);
            Built::WaterMs(bgl, pipes)
        }
        JobKind::Linear(v) => {
            let src = (i.linear.as_ref()).expect("planned only with the linear tier asked for");
            let shaders = src.shaders(d, v.terms, v.maps);
            Built::Linear(
                v,
                Box::new(src.build(d, &shaders, v.format(i.float), v.samples())),
            )
        }
        JobKind::LampMap => Built::LampMap(Box::new(lamp_map::LampPass::new(d, &i.tnl_groups[1]))),
        JobKind::Blend(part, hdr, ms) => {
            let src = (i.blend.as_ref()).expect("planned only with the linear blend asked for");
            let mesh = || i.mesh_source();
            let built = src.build(d, part, (hdr, ms), i.float, mesh, i.linear.as_ref());
            Built::Blend(hdr, ms, built)
        }
        JobKind::Over(effect, ms) => {
            let webgl2 = i.webgl2 && !ms;
            match effect {
                Effect::Ao => Built::OverAo(ms, Box::new(ao::over(d, ms, webgl2, i.float))),
                Effect::ShadowMap => {
                    Built::OverShadowMap(ms, Box::new(shadow_map::over(d, ms, webgl2, i.float)))
                }
                Effect::Cascades => {
                    let over = shadow_map::over_cascades(d, ms, webgl2, i.float);
                    Built::OverCascades(ms, i.float, Box::new(over))
                }
                Effect::Atmosphere => {
                    Built::OverAtmosphere(ms, Box::new(atmosphere::over(d, ms, webgl2, i.float)))
                }
            }
        }
        JobKind::Toon(v) => {
            let src = i.toon.as_ref().expect("planned only with toon asked for");
            let shaders = src.shaders(d, v.linear, v.blend);
            Built::Toon(v, Box::new(src.build(d, &shaders, v, i.float)))
        }
        JobKind::Surface(v) => {
            let src = (i.surface.as_ref()).expect("planned only with surfaces asked for");
            let shaders = src.shaders(d, v.linear, v.blend, v.fill, v.relief);
            Built::Surface(v, Box::new(src.build(d, &shaders, v, i.float)))
        }
    }
}

/// A gate precompile workers wait at once a job is theirs (tests: a job
/// held "in flight" while a frame needs its pass).
#[derive(Default)]
pub struct Hold {
    open: Mutex<bool>,
    wake: std::sync::Condvar,
    crash: std::sync::atomic::AtomicBool,
}

impl Hold {
    /// Let every held job go on, into a panic: a driver's, say.
    pub fn crash(&self) {
        self.crash.store(true, std::sync::atomic::Ordering::SeqCst);
        self.release();
    }

    /// Whether [`release`](Self::release) was called.
    pub fn is_open(&self) -> bool {
        *self.open.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Let every held job go on.
    pub fn release(&self) {
        *self.open.lock().unwrap_or_else(|e| e.into_inner()) = true;
        self.wake.notify_all();
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn wait(&self) {
        let mut open = self.open.lock().unwrap_or_else(|e| e.into_inner());
        while !*open {
            open = self.wake.wait(open).unwrap_or_else(|e| e.into_inner());
        }
        drop(open);
        let crash = self.crash.load(std::sync::atomic::Ordering::SeqCst);
        assert!(!crash, "a test asked this job to fail");
    }
}

#[derive(Default)]
struct Queue {
    pending: VecDeque<JobKind>,
    running: Vec<JobKind>,
}

/// The jobs of the requests since it was last idle, one request at a time.
#[derive(Default)]
pub(crate) struct Warmup {
    queue: Arc<Mutex<Queue>>,
    /// The request's jobs, done or not.
    jobs: Vec<JobKind>,
    inputs: Option<Arc<Inputs>>,
    #[cfg(not(target_arch = "wasm32"))]
    rx: Option<std::sync::mpsc::Receiver<(JobKind, Option<Built>)>>,
    #[cfg(not(target_arch = "wasm32"))]
    workers: Vec<std::thread::JoinHandle<()>>,
    total: u32,
    done: u32,
    threads: u32,
    /// When the first of these requests started; `running`: the time since
    /// still counts.
    began: Option<Instant>,
    running: bool,
    elapsed_us: u32,
    /// No workers: the renderer hands over a step after each frame.
    paced: Option<Paced>,
}

/// Where a paced warm-up is.
#[derive(Default)]
struct Paced {
    /// What was handed to the GPU process and it isn't through: the flag it
    /// raises then, and the jobs that ends.
    fence: Option<(Arc<AtomicBool>, u32)>,
    /// Jobs ended on this side since the last fence.
    owed: u32,
    /// The job being filled, and its families.
    hand: Option<(JobKind, Vec<Filler>)>,
}

fn lock(q: &Mutex<Queue>) -> std::sync::MutexGuard<'_, Queue> {
    q.lock().unwrap_or_else(|e| e.into_inner())
}

impl Warmup {
    /// A warm-up with workers, or (`paced`) without: always on the Web.
    #[allow(clippy::field_reassign_with_default)]
    pub fn new(paced: bool) -> Warmup {
        // (It joins its workers when dropped, so no struct update.)
        let mut warm = Warmup::default();
        warm.paced = paced.then(Paced::default);
        warm
    }

    pub fn paced(&self) -> bool {
        self.paced.is_some()
    }

    /// Jobs a worker holds right now (paced: 1 while something is in hand or
    /// on its way).
    pub fn running(&self) -> u32 {
        match &self.paced {
            Some(p) => u32::from(p.hand.is_some() || p.fence.is_some()),
            None => lock(&self.queue).running.len() as u32,
        }
    }

    /// The request still going asked for `kind`: installed, or a
    /// [`wait_for`](Self::wait_for) away.
    pub fn asked(&self, kind: JobKind) -> bool {
        !self.is_idle() && self.jobs.contains(&kind)
    }

    /// Nothing queued or running.
    pub fn is_idle(&self) -> bool {
        self.done >= self.total
    }

    pub fn status(&self) -> trino_core::PrecompileStatus {
        let elapsed_us = match (self.began, self.is_idle()) {
            (Some(t), false) => t.elapsed().as_micros().min(u32::MAX as u128) as u32,
            _ => self.elapsed_us,
        };
        trino_core::PrecompileStatus {
            done: self.done,
            total: self.total,
            elapsed_us,
            threads: self.threads,
        }
    }

    /// Start `jobs` on up to `threads` workers (a paced warm-up only queues
    /// them). The jobs before must be over; these count behind them.
    // One thread on the Web, whose wgpu handles are not `Send`.
    #[cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]
    pub fn start(&mut self, jobs: Vec<JobKind>, inputs: Inputs, threads: u32) {
        debug_assert!(self.is_idle(), "finish the last request first");
        let count = jobs.len() as u32;
        self.total += count;
        self.began.get_or_insert_with(Instant::now);
        self.running = true;
        let inputs = Arc::new(inputs);
        self.jobs.clone_from(&jobs);
        lock(&self.queue).pending = jobs.into();
        self.inputs = Some(inputs.clone());
        if self.paced.is_some() {
            self.threads = (count > 0) as u32;
        } else {
            #[cfg(not(target_arch = "wasm32"))]
            self.spawn(inputs, threads.max(1).min(count));
            #[cfg(target_arch = "wasm32")]
            let _ = (inputs, threads);
        }
        self.settle();
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn spawn(&mut self, inputs: Arc<Inputs>, n: u32) {
        self.threads = n;
        let (tx, rx) = std::sync::mpsc::channel();
        self.rx = Some(rx);
        self.workers = (0..n)
            .map(|w| {
                let (queue, inputs, tx) = (self.queue.clone(), inputs.clone(), tx.clone());
                std::thread::Builder::new()
                    .name(format!("trino-precompile-{w}"))
                    .spawn(move || worker(&queue, &inputs, &tx))
                    .expect("spawn a precompile worker")
            })
            .collect();
    }

    /// Frames and requests moved to the float format `float`: the queued
    /// jobs for another are not built. (One a worker holds is.)
    pub fn abandon(&mut self, float: wgpu::TextureFormat) {
        if self.inputs.as_ref().is_none_or(|i| i.float == float) {
            return;
        }
        {
            let mut q = lock(&self.queue);
            let before = q.pending.len();
            q.pending.retain(|k| !k.over_float());
            // (`asked`: one a worker holds ends in the parked passes.)
            self.jobs.retain(|k| !k.over_float());
            self.total -= (before - q.pending.len()) as u32;
        }
        if let Some(p) = &mut self.paced
            && p.hand.as_ref().is_some_and(|(k, _)| k.over_float())
        {
            p.hand = None;
            self.total -= 1;
        }
        self.settle();
    }

    /// Finished results so far (a paced warm-up has none here).
    pub fn poll(&mut self) -> Vec<Built> {
        #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
        let mut out = Vec::new();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(rx) = &self.rx {
            let end = loop {
                match rx.try_recv() {
                    Ok((_, b)) => {
                        out.extend(b);
                        self.done += 1;
                    }
                    Err(end) => break end,
                }
            };
            // Every worker gone with jobs left (one panicked): the frames
            // build those, and the next request gets its turn.
            if end == std::sync::mpsc::TryRecvError::Disconnected {
                lock(&self.queue).pending.clear();
                self.done = self.total;
            }
        }
        self.settle();
        out
    }

    /// Paced: whether the GPU process is through what was handed over, so
    /// that the next step may be; the jobs that ends are done.
    pub fn open(&mut self, device: &wgpu::Device) -> bool {
        let held = (self.inputs.as_ref())
            .and_then(|i| i.hold.as_ref())
            .is_some_and(|h| !h.is_open());
        let Some(p) = &mut self.paced else {
            return false;
        };
        let Some((through, jobs)) = &p.fence else {
            return true;
        };
        if !through.load(Ordering::Acquire) {
            // (Runs the callbacks where the page has no event for them:
            // WebGL2.)
            let _ = device.poll(wgpu::PollType::Poll);
        }
        if held || !through.load(Ordering::Acquire) {
            return false;
        }
        self.done += *jobs;
        p.fence = None;
        self.settle();
        true
    }

    /// Paced: build one pipeline of the job in hand, if there is one.
    pub fn build_one(&mut self) -> bool {
        let Some(p) = &mut self.paced else {
            return false;
        };
        let Some((_, families)) = &p.hand else {
            return false;
        };
        let built = families.iter().any(|f| f.build_one());
        if families.iter().all(|f| f.complete()) {
            p.hand = None;
            p.owed += 1;
        }
        built
    }

    /// Paced: the next queued job, to be given to [`hold_job`](Self::hold_job).
    pub fn next_job(&mut self) -> Option<(JobKind, Arc<Inputs>)> {
        let inputs = self.inputs.clone()?;
        let kind = lock(&self.queue).pending.pop_front()?;
        Some((kind, inputs))
    }

    /// Paced: the pass of `kind` is there; `families`: what to fill of it.
    pub fn hold_job(&mut self, kind: JobKind, families: Vec<Filler>) {
        let Some(p) = &mut self.paced else {
            return;
        };
        if families.iter().all(|f| f.complete()) {
            p.owed += 1;
        } else {
            p.hand = Some((kind, families));
        }
    }

    /// Paced: a step was taken (`made`: it created pipelines). What it ended
    /// counts once the GPU process is through everything submitted so far.
    pub fn arm(&mut self, queue: &wgpu::Queue, made: bool) {
        let Some(p) = &mut self.paced else {
            return;
        };
        if !made && p.owed == 0 {
            return;
        }
        let through = Arc::new(AtomicBool::new(false));
        let raise = through.clone();
        queue.on_submitted_work_done(move || raise.store(true, Ordering::Release));
        p.fence = Some((through, std::mem::take(&mut p.owed)));
    }

    /// The render thread is about to build `kind` itself: a running job is
    /// waited for. A queued one leaves the queue (counted done: the frame
    /// builds it), unless it fills families: the frame builds only what it
    /// draws of them, and the job the rest. Returns every result received
    /// meanwhile.
    pub fn wait_for(&mut self, kind: JobKind) -> Vec<Built> {
        if self.is_idle() {
            return Vec::new();
        }
        if !kind.families() {
            let mut q = lock(&self.queue);
            if let Some(at) = q.pending.iter().position(|k| *k == kind) {
                q.pending.remove(at);
                match &mut self.paced {
                    // (Done once the frame that builds it is through.)
                    Some(p) => p.owed += 1,
                    None => self.done += 1,
                }
            }
        }
        #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
        let mut out = Vec::new();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(rx) = &self.rx {
            // A worker sends before it leaves `running`: while it is there
            // the result is on its way (one that panicked leaves without).
            while lock(&self.queue).running.contains(&kind) {
                if let Ok((k, b)) = rx.recv_timeout(std::time::Duration::from_millis(20)) {
                    out.extend(b);
                    self.done += 1;
                    if k == kind {
                        break;
                    }
                }
            }
            while let Ok((_, b)) = rx.try_recv() {
                out.extend(b);
                self.done += 1;
            }
        }
        self.settle();
        out
    }

    /// Run every remaining job to the end (blocking requests, drop) and
    /// return the results. A paced warm-up gives its queue up: the renderer
    /// hands it over first, where it wants it built.
    pub fn finish(&mut self) -> Vec<Built> {
        #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
        let mut out = Vec::new();
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(rx) = &self.rx {
            while self.done < self.total {
                match rx.recv() {
                    Ok((_, b)) => {
                        out.extend(b);
                        self.done += 1;
                    }
                    // Every worker gone (one panicked): stop waiting.
                    Err(_) => break,
                }
            }
        }
        if let Some(p) = &mut self.paced {
            *p = Paced::default();
        }
        self.done = self.total;
        self.settle();
        out
    }

    /// Done: freeze the elapsed time, let the workers and inputs go.
    fn settle(&mut self) {
        if !self.is_idle() {
            return;
        }
        if let (Some(t), true) = (self.began, std::mem::take(&mut self.running)) {
            self.elapsed_us = t.elapsed().as_micros().min(u32::MAX as u128) as u32;
        }
        self.inputs = None;
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.rx = None;
            for w in self.workers.drain(..) {
                let _ = w.join();
            }
        }
    }
}

impl Drop for Warmup {
    fn drop(&mut self) {
        lock(&self.queue).pending.clear();
        let _ = self.finish();
    }
}

/// A job in a worker's hands: out of `running` however it ends, so nobody
/// waits for one that panicked.
#[cfg(not(target_arch = "wasm32"))]
struct Held<'a>(&'a Mutex<Queue>, JobKind);

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Held<'_> {
    fn drop(&mut self) {
        lock(self.0).running.retain(|k| *k != self.1);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn worker(
    queue: &Mutex<Queue>,
    inputs: &Inputs,
    tx: &std::sync::mpsc::Sender<(JobKind, Option<Built>)>,
) {
    let _scope = super::pipes::warm_scope(&inputs.entry);
    loop {
        let kind = {
            let mut q = lock(queue);
            let Some(k) = q.pending.pop_front() else {
                break;
            };
            q.running.push(k);
            k
        };
        let _held = Held(queue, kind);
        if let Some(h) = &inputs.hold {
            h.wait();
        }
        let _ = tx.send((kind, run(kind, inputs)));
    }
}
