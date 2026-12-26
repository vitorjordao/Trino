//! Pipeline warm-up (issue #101, ADR 0031): the passes the renderer
//! otherwise builds the first time a frame needs them, built ahead on a
//! pool of worker threads (one job per frame on the Web, which has none).
//!
//! A job builds one pass's pipelines from cloned handles ([`Inputs`]) and
//! sends the result back; the render thread installs it
//! (`PcRenderer::warm_install`) where the lazy code would have built it, so
//! drawing never depends on whether a warm-up ran. A frame that needs a
//! pass still in flight waits for that job ([`Warmup::wait_for`]); one
//! still queued is taken off the queue and built inline, as before.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, OnceLock};

use trino_core::CvdMode;

use super::cvd::CvdKind;
use super::{MSAA_SAMPLES, WaterGpu, scene_pipelines, upscale};
use super::{
    OFFSCREEN_FORMAT, SceneSources, StereoView, ao, atmosphere, blend, cvd, depth_blit, gpu_tnl,
    lamp_map, linear, post, shadow, shadow_map, stereo,
};
use web_time::Instant;

/// One lazily built pass.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum JobKind {
    /// The four scene pipelines at 4× MSAA.
    MsScene,
    /// The blob/planar shadow pipelines at this many samples.
    ShadowPipes(u32),
    /// The SSAO pass (`true`: over the multisampled depth).
    Ao(bool),
    /// The shadow map's light and composite pipelines (`true`: MSAA).
    ShadowMap(bool),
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
}

/// A full-screen effect the post stack's scene goes through.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Effect {
    Ao,
    ShadowMap,
    Atmosphere,
}

/// What a job built.
pub(crate) enum Built {
    MsScene(Box<[wgpu::RenderPipeline; super::SCENE_PIPES]>),
    ShadowPipes(u32, Box<shadow::ShadowPipes>),
    Ao(bool, Box<ao::AoPass>),
    ShadowMap(bool, Box<shadow_map::MapPass>),
    Atmosphere(bool, bool, Box<atmosphere::AtmosPass>),
    Upscale(Box<upscale::Upscale>),
    DepthBlit(Box<depth_blit::DepthBlit>),
    Cvd(CvdMode, CvdKind, wgpu::RenderPipeline),
    Hdr(bool, Box<post::HdrSet>),
    HdrGpu(bool, [wgpu::RenderPipeline; gpu_tnl::MESH_PIPES]),
    Post(Box<post::PostPass>),
    Stereo(StereoView, wgpu::RenderPipeline),
    GpuTnl(Box<gpu_tnl::GpuTnl>),
    GpuTnlMs([wgpu::RenderPipeline; gpu_tnl::MESH_PIPES]),
    WaterMs(wgpu::BindGroupLayout, [wgpu::RenderPipeline; 2]),
    Linear(linear::Variant, Box<linear::LinearPipes>),
    LampMap(Box<lamp_map::LampPass>),
    Blend(bool, bool, blend::BuiltPart),
    OverAo(bool, Box<ao::OverAo>),
    OverShadowMap(bool, Box<blend::Over>),
    OverAtmosphere(bool, Box<blend::Over>),
}

/// The handles every job builds from, cloned once per request (wgpu
/// handles are reference-counted and `Send + Sync` off the Web).
pub(crate) struct Inputs {
    /// The renderer's cache and counters (the jobs' [`super::pipes`] scope).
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
    /// The linear-light tier's layouts, where the request asks for it.
    pub linear: Option<linear::LinearSource>,
    /// The linear blend's, where the request asks for it.
    pub blend: Option<blend::BlendSource>,
}

impl Inputs {
    fn mesh_source(&self) -> gpu_tnl::MeshSource {
        let [g0, g1, g2] = &self.tnl_groups;
        self.gpu_source
            .get_or_init(|| gpu_tnl::MeshSource::new(&self.device, [g0, g1, g2], self.webgl2))
            .clone()
    }
}

/// Build one pass. Runs on a worker (native) or the render thread (Web).
pub(crate) fn build(kind: JobKind, i: &Inputs) -> Built {
    let d = &i.device;
    match kind {
        JobKind::MsScene => Built::MsScene(Box::new(scene_pipelines(
            d,
            &i.sources,
            MSAA_SAMPLES,
            OFFSCREEN_FORMAT,
        ))),
        JobKind::ShadowPipes(n) => Built::ShadowPipes(
            n,
            Box::new(shadow::ShadowPipes::new(d, &i.sources, n, OFFSCREEN_FORMAT)),
        ),
        JobKind::Ao(ms) => Built::Ao(
            ms,
            Box::new(ao::AoPass::new(d, OFFSCREEN_FORMAT, ms, i.webgl2 && !ms)),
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
        JobKind::Atmosphere(hdr, ms) => Built::Atmosphere(
            hdr,
            ms,
            Box::new(atmosphere::AtmosPass::new(
                d,
                if hdr {
                    post::HDR_FORMAT
                } else {
                    OFFSCREEN_FORMAT
                },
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
            )),
        ),
        JobKind::HdrGpu(ms) => {
            let samples = if ms { MSAA_SAMPLES } else { 1 };
            let pipes = gpu_tnl::pipelines(d, &i.mesh_source(), samples, post::HDR_FORMAT);
            Built::HdrGpu(ms, pipes)
        }
        JobKind::Post => Built::Post(Box::new(post::PostPass::new(d, i.hdr))),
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
            let shaders = src.shaders(d, v.terms, v.lamps);
            Built::Linear(v, Box::new(src.build(d, &shaders, v.format(), v.samples())))
        }
        JobKind::LampMap => Built::LampMap(Box::new(lamp_map::LampPass::new(d, &i.tnl_groups[1]))),
        JobKind::Blend(part, hdr, ms) => {
            let src = (i.blend.as_ref()).expect("planned only with the linear blend asked for");
            let mesh = || i.mesh_source();
            let built = src.build(d, part, (hdr, ms), mesh, i.linear.as_ref());
            Built::Blend(hdr, ms, built)
        }
        JobKind::Over(effect, ms) => {
            let webgl2 = i.webgl2 && !ms;
            match effect {
                Effect::Ao => Built::OverAo(ms, Box::new(ao::over(d, ms, webgl2))),
                Effect::ShadowMap => {
                    Built::OverShadowMap(ms, Box::new(shadow_map::over(d, ms, webgl2)))
                }
                Effect::Atmosphere => {
                    Built::OverAtmosphere(ms, Box::new(atmosphere::over(d, ms, webgl2)))
                }
            }
        }
    }
}

/// A gate precompile workers wait at once a job is theirs (tests: a job
/// held "in flight" while a frame needs its pass).
#[derive(Default)]
pub struct Hold {
    open: Mutex<bool>,
    wake: std::sync::Condvar,
}

impl Hold {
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
    }
}

#[derive(Default)]
struct Queue {
    /// With what each builds from: its own request's.
    pending: VecDeque<(JobKind, Arc<Inputs>)>,
    running: Vec<JobKind>,
    /// Workers that will still look at `pending`.
    #[cfg(not(target_arch = "wasm32"))]
    workers: u32,
}

/// The state of the last request, and of those it was queued behind.
#[derive(Default)]
pub(crate) struct Warmup {
    queue: Arc<Mutex<Queue>>,
    /// The requests' jobs, done or not.
    jobs: Vec<JobKind>,
    #[cfg(not(target_arch = "wasm32"))]
    results: Option<(Sender, std::sync::mpsc::Receiver<(JobKind, Built)>)>,
    #[cfg(not(target_arch = "wasm32"))]
    workers: Vec<std::thread::JoinHandle<()>>,
    total: u32,
    done: u32,
    threads: u32,
    started: Option<Instant>,
    elapsed_us: u32,
}

#[cfg(not(target_arch = "wasm32"))]
type Sender = std::sync::mpsc::Sender<(JobKind, Built)>;

fn lock(q: &Mutex<Queue>) -> std::sync::MutexGuard<'_, Queue> {
    q.lock().unwrap_or_else(|e| e.into_inner())
}

impl Warmup {
    /// Jobs a worker holds right now.
    pub fn running(&self) -> u32 {
        lock(&self.queue).running.len() as u32
    }

    /// A request still going asked for `kind`: installed, or a
    /// [`wait_for`](Self::wait_for) away.
    pub fn asked(&self, kind: JobKind) -> bool {
        !self.is_idle() && self.jobs.contains(&kind)
    }

    /// Nothing queued or running.
    pub fn is_idle(&self) -> bool {
        self.done >= self.total
    }

    pub fn status(&self) -> trino_core::PrecompileStatus {
        let elapsed_us = match (self.started, self.is_idle()) {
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

    /// Queue `jobs` on up to `threads` workers (the Web runs them in
    /// [`poll`](Self::poll), one per call), behind those of a request that
    /// is still going: nothing waits for it, and the status counts both.
    // One thread on the Web, whose wgpu handles are not `Send`.
    #[cfg_attr(target_arch = "wasm32", allow(clippy::arc_with_non_send_sync))]
    pub fn start(&mut self, jobs: Vec<JobKind>, inputs: Inputs, threads: u32) {
        if self.is_idle() {
            self.jobs.clear();
            (self.total, self.done, self.threads) = (0, 0, 0);
            self.started = Some(Instant::now());
            self.elapsed_us = 0;
        }
        self.total += jobs.len() as u32;
        self.jobs.extend_from_slice(&jobs);
        let inputs = Arc::new(inputs);
        let queued = {
            let mut q = lock(&self.queue);
            q.pending
                .extend(jobs.into_iter().map(|k| (k, inputs.clone())));
            q.pending.len() as u32
        };
        #[cfg(target_arch = "wasm32")]
        {
            let _ = threads;
            self.threads = (queued > 0) as u32;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            // (Counted under the queue's lock: a worker that finds it empty
            // leaves the count there, so no job is left to one that is gone.)
            let more = {
                let mut q = lock(&self.queue);
                let more = (threads.max(1).min(queued)).saturating_sub(q.workers);
                q.workers += more;
                self.threads = self.threads.max(q.workers);
                more
            };
            let (tx, _) = self.results.get_or_insert_with(std::sync::mpsc::channel);
            for _ in 0..more {
                let (queue, entry, tx) = (self.queue.clone(), inputs.entry.clone(), tx.clone());
                let w = self.workers.len();
                self.workers.push(
                    std::thread::Builder::new()
                        .name(format!("trino-precompile-{w}"))
                        .spawn(move || worker(&queue, &entry, &tx))
                        .expect("spawn a precompile worker"),
                );
            }
        }
        self.settle();
    }

    /// The next result, waiting for it while `wait` says a worker may still
    /// send one (a worker that panicked never will).
    #[cfg(not(target_arch = "wasm32"))]
    fn next(&mut self, wait: impl Fn(&Queue) -> bool) -> Option<(JobKind, Built)> {
        let (_, rx) = self.results.as_ref()?;
        loop {
            let more = wait(&lock(&self.queue));
            // (Looked at before the channel: a worker sends first.)
            if !more {
                let got = rx.try_recv().ok();
                self.done += got.is_some() as u32;
                return got;
            }
            if let Ok(got) = rx.recv_timeout(std::time::Duration::from_millis(20)) {
                self.done += 1;
                return Some(got);
            }
        }
    }

    /// Finished results so far (the Web builds one queued job first).
    pub fn poll(&mut self) -> Vec<Built> {
        let mut out = Vec::new();
        #[cfg(target_arch = "wasm32")]
        {
            let next = lock(&self.queue).pending.pop_front();
            if let Some((kind, inputs)) = next {
                let _scope = super::pipes::warm_scope(&inputs.entry);
                out.push(build(kind, &inputs));
                self.done += 1;
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        while let Some((_, b)) = self.next(|_| false) {
            out.push(b);
        }
        self.settle();
        out
    }

    /// The render thread is about to build `kind` itself: a queued job
    /// leaves the queue (counted done: the frame builds it), a running one
    /// is waited for. Returns every result received meanwhile.
    pub fn wait_for(&mut self, kind: JobKind) -> Vec<Built> {
        if self.is_idle() {
            return Vec::new();
        }
        {
            let mut q = lock(&self.queue);
            if let Some(at) = q.pending.iter().position(|(k, _)| *k == kind) {
                q.pending.remove(at);
                self.done += 1;
            }
        }
        #[cfg_attr(target_arch = "wasm32", allow(unused_mut))]
        let mut out = Vec::new();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut there = false;
            while let Some((k, b)) = self.next(|q| !there && q.running.contains(&kind)) {
                there |= k == kind;
                out.push(b);
            }
        }
        self.settle();
        out
    }

    /// Run every remaining job to the end (blocking requests, drop) and
    /// return the results.
    pub fn finish(&mut self) -> Vec<Built> {
        let mut out = Vec::new();
        #[cfg(target_arch = "wasm32")]
        while !self.is_idle() {
            let before = self.done;
            out.extend(self.poll());
            if self.done == before {
                break;
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            while let Some((_, b)) = self.next(|q| q.workers > 0) {
                out.push(b);
            }
            // (Fewer when a worker panicked: stop waiting.)
            self.done = self.total;
            self.settle();
        }
        out
    }

    /// Done: freeze the elapsed time, let the workers and inputs go.
    fn settle(&mut self) {
        if !self.is_idle() {
            return;
        }
        if let Some(t) = self.started.take() {
            self.elapsed_us = t.elapsed().as_micros().min(u32::MAX as u128) as u32;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            self.results = None;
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

/// A worker's place in the queue's counts, given back however it ends: a
/// job that panicked is not waited for.
#[cfg(not(target_arch = "wasm32"))]
struct Place<'a> {
    queue: &'a Mutex<Queue>,
    job: Option<JobKind>,
    left: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for Place<'_> {
    fn drop(&mut self) {
        let mut q = lock(self.queue);
        q.running.retain(|k| Some(*k) != self.job);
        if !self.left {
            q.workers -= 1;
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn worker(queue: &Mutex<Queue>, entry: &Arc<super::pipes::DeviceEntry>, tx: &Sender) {
    let _scope = super::pipes::warm_scope(entry);
    let mut place = Place {
        queue,
        job: None,
        left: false,
    };
    loop {
        let (kind, inputs) = {
            let mut q = lock(queue);
            let Some((kind, inputs)) = q.pending.pop_front() else {
                q.workers -= 1;
                place.left = true;
                break;
            };
            q.running.push(kind);
            (kind, inputs)
        };
        place.job = Some(kind);
        if let Some(h) = &inputs.hold {
            h.wait();
        }
        let built = build(kind, &inputs);
        let _ = tx.send((kind, built));
        lock(queue).running.retain(|k| *k != kind);
        place.job = None;
    }
}
