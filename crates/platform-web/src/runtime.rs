//! The page's side of a Trino game: the canvas and its size, the frame
//! loop on `requestAnimationFrame`, audio unlock, fullscreen and Pointer
//! Lock, the asset pack, panics.
//!
//! [`WebHost`] is the backend set (renderer, audio, input, platform) on one
//! canvas; [`run`] drives a closure once per animation frame with it;
//! [`run_game`] is the whole thing for a [`Game`] — what a standalone
//! project's `web` crate calls (the Web twin of `trino-runner-pc`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use trino_core::{DisplayInfo, DisplaySettings, Game, InputInfo, Renderer, Vec2};
use trino_render_wgpu::sim::native_internal;
use trino_render_wgpu::{FrameMeter, MemoryPolicy, PcRenderer, SimProfile, WebBackend};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{HtmlCanvasElement, WebGl2RenderingContext};

use crate::assets::{LoadReport, TextureTarget};
use crate::bundles::Cache;
use crate::memory::{
    CALM_MS, Cause, DRAIN_FRAMES, Gate, Guard, Ladder, Losses, MAX_LOSSES, scaled,
};
use crate::{WebAudio, WebInput, WebPlatform};

/// How a page runs a game.
#[derive(Clone, Debug)]
pub struct WebConfig {
    /// The `<canvas>` element's id (`trino.toml` `[web] canvas_id`).
    pub canvas_id: String,
    /// The save's name in `localStorage`.
    pub save_name: String,
    /// The picture's profile: [`SimProfile::Web`] (the browser's own), or a
    /// console's look for fun (`?sim=n64`).
    pub profile: SimProfile,
    pub backend: WebBackend,
    /// Integer pixel scale of the native-like picture (0 = auto, the PC's
    /// `auto_pixel_scale`).
    pub pixel_scale: u32,
    /// 4× MSAA on the picture (not on WebGL2, which can't sample the
    /// multisampled depth the AO and water read).
    pub msaa: bool,
    /// A fixed canvas size in CSS pixels (`?size=640x480`: tests and
    /// screenshots); `None` fills the canvas's element.
    pub fixed_size: Option<(u32, u32)>,
    /// Where Binomial's transcoder lives (the KTX2 textures).
    pub basis_js: String,
    pub basis_wasm: String,
    /// The quality preset forced for this run (`?quality=low|…|auto`;
    /// High in a self-test or a smoke run), else the player's choice or
    /// the project's default (`crate::quality`).
    pub quality: Option<String>,
    /// Read and store the player's quality choice in `localStorage` (not
    /// in a self-test or a smoke run).
    pub keep_quality: bool,
    /// Accessibility settings forced for this run
    /// (`?access=cvd=deuteranopia,text_scale=200`), over the stored ones.
    pub access: Option<String>,
    /// Read and store the player's accessibility settings in `localStorage`
    /// (`trino-access:<name>`; not in a self-test, a smoke run or under
    /// `?access`).
    pub keep_access: bool,
    /// Read and store the achievements in `localStorage`
    /// (`trino-services:<name>`; not in a self-test or a smoke run).
    pub keep_services: bool,
    /// The color-vision simulation view (`?cvd=deuteranopia`, a review
    /// tool like the PC's `TRINO_CVD`).
    pub cvd: trino_core::CvdMode,
    /// What the surfaces are made of in the lit frame's place, and its range
    /// in meters (`?view=depth:0,20`, the PC's `TRINO_VIEW`; ADR 0119).
    pub view: Option<(trino_core::DebugView, Option<(f32, f32)>)>,
    /// A pinned wall clock (`?unix=<seconds>`, the PC's `TRINO_UNIX_TIME`).
    pub unix: Option<u64>,
    /// Read and store the player's key bindings in `localStorage`
    /// (`trino-input:<name>`; not in a self-test or a smoke run).
    pub keep_input: bool,
    /// The longest `dt` a frame gets, in seconds
    /// ([`trino_core::frame_time::MAX_DT`], 0.1, by default; the PC's
    /// `RunConfig::max_dt`). A hidden tab gets no frames: the first one back
    /// lasts this long. `Platform::frame_seconds` is the uncut time.
    pub max_dt: f32,
    /// The most bytes of new meshes a frame's draws send to the GPU (a
    /// triangle takes 168): the draws past it show nothing until a later frame
    /// has room. `None`, the default: whatever is drawn is there at once, and
    /// a view full of new meshes takes a longer frame
    /// ([`trino_core::preload_model`] is the other way out).
    pub mesh_upload_budget: Option<u32>,
    /// Let go of the page's copy of a mesh the GPU holds, two seconds after
    /// its first draw, unless something on the CPU read it (a mapped shadow, a
    /// draw the GPU path refuses, `inspect_model`). Off by default: something
    /// that reads one later goes without it (no shadow, no draw, `false`) for
    /// the time a second read of the pack or bundle takes, from the browser's
    /// cache when it kept them.
    pub release_meshes: bool,
    /// Frames after which a render target of the game that was neither drawn
    /// nor shown is let go of; `begin_target` makes it again. Off by default,
    /// as a target keeps its picture until it is drawn again: only for a game
    /// that draws its targets in every frame that shows them.
    pub idle_targets: Option<u32>,
    /// Keep the bytes of every asset group's bundle: a level loaded again
    /// needs no request, for a page that must go on without a network. Off by
    /// default: they go once the group is up, and come again from the
    /// browser's cache or the server.
    pub keep_bundles: bool,
    /// The pipelines the page builds ahead, asked for before the game's
    /// first frame (after the quality calibration, if any) and built from
    /// then on, one each time the browser is through the last (ADR 0113):
    /// `CURRENT` by default, what the settings then on draw with. A game
    /// under `PostSettings::precision: Bits32` says so here
    /// (`CURRENT.with_precision(ScenePrecision::Bits32)`), or its first
    /// frames build theirs at once; its linear tier too (`with_linear`).
    /// `EVERYTHING` (every preset, MSAA on and off, every color-vision view)
    /// is hundreds of pipelines, most of them never drawn with.
    /// `None`: only what the game asks for (`Renderer::precompile`).
    pub precompile: Option<trino_core::PrecompileRequest>,
}

impl WebConfig {
    /// Defaults for a game called `save_name`, refined by the page's
    /// [`Query`] (`?backend=webgl2&sim=n64&scale=2&size=640x480&msaa=0
    /// &quality=low`).
    pub fn new(save_name: &str, query: &Query) -> Self {
        let deterministic = query.has("selftest") || query.get("frames").is_some();
        let size = query.get("size").and_then(|s| {
            let (w, h) = s.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        });
        WebConfig {
            canvas_id: "trino-canvas".into(),
            save_name: save_name.into(),
            profile: query
                .get("sim")
                .and_then(|s| SimProfile::parse(&s))
                .unwrap_or(SimProfile::Web),
            backend: query
                .get("backend")
                .and_then(|s| WebBackend::parse(&s))
                .unwrap_or_default(),
            pixel_scale: query.get("scale").and_then(|s| s.parse().ok()).unwrap_or(0),
            msaa: query.get("msaa").is_none_or(|v| v != "0"),
            fixed_size: size,
            basis_js: "basis/basis_transcoder.js".into(),
            basis_wasm: "basis/basis_transcoder.wasm".into(),
            quality: query
                .get("quality")
                .or_else(|| deterministic.then(|| "high".into())),
            keep_quality: !deterministic,
            access: query.get("access"),
            keep_access: !deterministic && query.get("access").is_none(),
            keep_services: !deterministic,
            cvd: query
                .get("cvd")
                .and_then(|m| trino_core::CvdMode::parse(&m))
                .unwrap_or_default(),
            view: query.get("view").and_then(|v| {
                trino_render_wgpu::view_named(&v)
                    .map_err(|why| crate::js::log(&format!("warning: ?view=: {why}")))
                    .ok()
            }),
            unix: query.get("unix").and_then(|v| v.trim().parse().ok()),
            keep_input: !deterministic,
            max_dt: trino_core::frame_time::MAX_DT,
            mesh_upload_budget: query.get("mesh_budget").and_then(|v| v.parse().ok()),
            release_meshes: query.get("release_meshes").is_some_and(|v| v != "0"),
            idle_targets: None,
            keep_bundles: false,
            precompile: Some(trino_core::PrecompileRequest::CURRENT),
        }
    }
}

/// The page URL's query (`?game=solid-eleven&selftest`).
#[derive(Clone, Debug, Default)]
pub struct Query(Vec<(String, String)>);

impl Query {
    pub fn from_location() -> Self {
        let search = web_sys::window()
            .and_then(|w| w.location().search().ok())
            .unwrap_or_default();
        let mut out = Vec::new();
        if let Ok(params) = web_sys::UrlSearchParams::new_with_str(&search) {
            for entry in params.entries() {
                let Ok(pair) = entry.map(|v| js_sys::Array::from(&v)) else {
                    continue;
                };
                out.push((
                    pair.get(0).as_string().unwrap_or_default(),
                    pair.get(1).as_string().unwrap_or_default(),
                ));
            }
        }
        Query(out)
    }

    pub fn get(&self, key: &str) -> Option<String> {
        self.0
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
    }

    /// The key is present (`?selftest`, `?selftest=1`).
    pub fn has(&self, key: &str) -> bool {
        self.0.iter().any(|(k, v)| k == key && v != "0")
    }
}

/// Log panics to the console and the page, restore the cursor, and end a
/// harness run.
pub fn install_panic_hook() {
    std::panic::set_hook(Box::new(|info| {
        // Restore the cursor so a trapped Pointer Lock or hidden cursor never
        // blocks the player after a panic (issue #221).
        if let Some(doc) = web_sys::window().and_then(|w| w.document()) {
            if doc.pointer_lock_element().is_some() {
                doc.exit_pointer_lock();
            }
            if let Ok(Some(el)) = doc.query_selector("canvas")
                && let Ok(html) = el.dyn_into::<web_sys::HtmlElement>()
            {
                let _ = html.style().set_property("cursor", "");
            }
        }
        // wgpu can't tell a context the browser took away from memory it was
        // refused ("Out of Memory"): the context can (issue #287).
        let cause = CONTEXT
            .with_borrow(|gl| gl.as_ref().is_some_and(|gl| gl.is_context_lost()))
            .then_some(Cause::ContextLost);
        let msg = match cause {
            Some(c) => format!("{}; panicked: {info}", c.error()),
            None => format!("panicked: {info}"),
        };
        crate::js::log(&msg);
        crate::js::trino_error_overlay(&msg);
        failed(&msg, cause);
        crate::js::trino_finish(false, Some(msg));
    }));
}

thread_local! {
    /// The canvas's WebGL2 context, for `getError` and `isContextLost`.
    static CONTEXT: RefCell<Option<WebGl2RenderingContext>> = const { RefCell::new(None) };
}

/// The canvas's `ResizeObserver` and its callback (kept alive together).
type Observer = (web_sys::ResizeObserver, Closure<dyn FnMut(js_sys::Array)>);
/// A `requestAnimationFrame` callback.
type FrameCallback = Closure<dyn FnMut(f64)>;

/// What went up before a question about memory: that many of the groups not
/// confirmed yet, and of the packs loaded from bytes.
#[derive(Clone, Copy, Default)]
struct Asked {
    groups: usize,
    loose: usize,
}

/// The backend set on one canvas.
pub struct WebHost {
    pub renderer: PcRenderer,
    pub audio: WebAudio,
    pub input: WebInput,
    pub platform: WebPlatform,
    pub meter: FrameMeter,
    pub canvas: HtmlCanvasElement,
    config: WebConfig,
    /// The canvas's device-pixel size, as the `ResizeObserver` last saw it.
    observed: Rc<Cell<(u32, u32)>>,
    /// The size the renderer has: `observed`, less what the GPU had no room
    /// for (`ladder`).
    applied: (u32, u32),
    /// The GPU's memory (issue #287, `crate::memory`).
    ladder: Ladder,
    guard: Guard,
    /// The targets must be made again, whatever their size.
    retarget: bool,
    /// The picture's size changed since `sync_size` last told the game.
    resized: bool,
    /// The first frame after a lost context came back (ms).
    back_at: Option<f64>,
    /// Meshes something asked for again are on their way.
    refilling: bool,
    /// They are still to be let go of.
    release: bool,
    /// The renderer's allocations as last asked about, and the frames since.
    allocations: (u64, u64),
    unasked: u32,
    /// WebGPU's answer on its way, and the groups it covers.
    question: Option<(Rc<Cell<bool>>, Asked)>,
    /// How often the browser took the context away.
    losses: Rc<Cell<Losses>>,
    /// The packs loaded, for a renderer that starts over: from their address,
    /// and those that came as bytes, which nobody else has.
    packs: Vec<String>,
    loose: Vec<Rc<Vec<u8>>>,
    /// How many of `loose` the GPU had room for.
    loose_fine: usize,
    /// What a pack load uploaded KTX2 textures as.
    pub texture_target: TextureTarget,
    /// Frames run, the audio state and the input summary last published
    /// to the page (`__trino.info`).
    frames: u64,
    last_audio: Option<bool>,
    last_input: String,
    /// The mouse or finger's buttons last told.
    last_buttons: u8,
    /// The fingers as last published (`__trino.info.touches`).
    last_touches: String,
    last_fingers: (trino_core::PointerSource, usize),
    last_device: Option<(bool, bool)>,
    /// The player's bus volumes as last stored (`trino-audio:<save_name>`
    /// in `localStorage`, the PC's `<save_name>.audio`).
    audio_key: String,
    audio_saved: trino_core::BusSettings,
    /// The accessibility settings' `localStorage` key
    /// (`trino-access:<save_name>`, the PC's `<save_name>.access`).
    access_key: String,
    /// Where the key bindings live (`trino-input:<save_name>`, the PC's
    /// `<save_name>.input`).
    input_key: String,
    /// The achievements' `localStorage` key (`trino-services:<save_name>`,
    /// the PC's `<save_name>.achievements`).
    services_key: String,
    /// The quality presets (#55): start, calibration, cap, requests.
    quality: crate::quality::WebQuality,
    /// [`WebConfig::precompile`], until the first game frame is due.
    boot_precompile: Option<trino_core::PrecompileRequest>,
    /// The boot warm-up (#101) is still to be reported.
    warm_pending: bool,
    _observer: Option<Observer>,
    /// The game's last call ([`on_closing`](Self::on_closing)).
    closing: Option<ClosingCallback>,
    hidden: crate::closing::HideCalls,
    /// The game's updates ([`note_update`](Self::note_update)).
    updates: u64,
}

/// What [`WebHost::on_closing`] keeps.
type ClosingCallback = Box<dyn FnMut(&mut WebHost)>;

fn local_storage() -> Option<web_sys::Storage> {
    web_sys::window().and_then(|w| w.local_storage().ok().flatten())
}

/// A canvas element's size in device pixels: the exact device-pixel box
/// where the browser reports it (Chrome, Firefox), else the CSS box × the
/// device-pixel ratio (Safari).
fn device_size(entry: &web_sys::ResizeObserverEntry) -> (u32, u32) {
    let dpr = web_sys::window().map_or(1.0, |w| w.device_pixel_ratio());
    let exact = js_sys::Reflect::get(entry, &"devicePixelContentBoxSize".into())
        .ok()
        .filter(|v| !v.is_undefined())
        .map(|v| js_sys::Array::from(&v))
        .and_then(|a| a.get(0).dyn_into::<web_sys::ResizeObserverSize>().ok());
    match exact {
        Some(s) => (s.inline_size() as u32, s.block_size() as u32),
        None => {
            let r = entry.content_rect();
            (
                (r.width() * dpr).round() as u32,
                (r.height() * dpr).round() as u32,
            )
        }
    }
}

impl WebHost {
    /// The renderer on `config.canvas_id` (WebGPU or WebGL2), audio, input
    /// listeners and the platform. Also loads the KTX2 transcoder.
    pub async fn new(config: WebConfig) -> Result<WebHost, String> {
        let window = web_sys::window().ok_or("no window")?;
        let document = window.document().ok_or("no document")?;
        let canvas: HtmlCanvasElement = document
            .get_element_by_id(&config.canvas_id)
            .ok_or_else(|| format!("no element #{}", config.canvas_id))?
            .dyn_into()
            .map_err(|_| format!("#{} is not a canvas", config.canvas_id))?;
        let dpr = window.device_pixel_ratio();
        if let Some((w, h)) = config.fixed_size {
            let style = canvas.style();
            let _ = style.set_property("width", &format!("{w}px"));
            let _ = style.set_property("height", &format!("{h}px"));
            let _ = style.set_property("flex", "none");
        }
        let css = (canvas.client_width().max(1), canvas.client_height().max(1));
        let size = match config.fixed_size {
            Some((w, h)) => ((w as f64 * dpr) as u32, (h as f64 * dpr) as u32),
            None => ((css.0 as f64 * dpr) as u32, (css.1 as f64 * dpr) as u32),
        };
        canvas.set_width(size.0.max(1));
        canvas.set_height(size.1.max(1));

        let mut renderer = PcRenderer::new_canvas(
            canvas.clone(),
            size.0,
            size.1,
            config.profile,
            config.backend,
        )
        .await
        .map_err(|e| format!("renderer: {e}"))?;
        CONTEXT.with_borrow_mut(|gl| *gl = webgl2(&canvas));
        let losses = listen_for_losses(&canvas);
        set_up(&mut renderer, &config);
        crate::js::trino_info("adapter", &renderer.adapter_info());
        crate::js::log(&format!(
            "TRINO_WEB: adapter=\"{}\" profile={:?} canvas={}x{} dpr={dpr} msaa={}",
            renderer.adapter_info(),
            config.profile,
            size.0,
            size.1,
            renderer.msaa()
        ));

        let ready = crate::js::trino_init_basis(&config.basis_js, &config.basis_wasm)
            .await
            .as_bool()
            .unwrap_or(false);
        if !ready {
            crate::js::log("warning: KTX2 transcoder missing: KTX2 textures won't load");
        }

        let observed = Rc::new(Cell::new(size));
        let observer = (config.fixed_size.is_none())
            .then(|| {
                let seen = observed.clone();
                let closure =
                    Closure::<dyn FnMut(js_sys::Array)>::new(move |entries: js_sys::Array| {
                        if let Ok(e) = entries.get(0).dyn_into::<web_sys::ResizeObserverEntry>() {
                            let (w, h) = device_size(&e);
                            if w > 0 && h > 0 {
                                seen.set((w, h));
                            }
                        }
                    });
                let observer =
                    web_sys::ResizeObserver::new(closure.as_ref().unchecked_ref()).ok()?;
                observer.observe(&canvas);
                Some((observer, closure))
            })
            .flatten();

        let input = WebInput::attach(&canvas);
        let mut platform = WebPlatform::new(&config.profile.caps(), &config.save_name);
        platform.groups.bundles.set_keep(config.keep_bundles);
        let texture_target = TextureTarget::of(&renderer);
        crate::js::trino_info("texture_target", texture_target.name());
        let audio_key = format!("trino-audio:{}", config.save_name);
        let access_key = format!("trino-access:{}", config.save_name);
        let mut platform = platform;
        let mut access = trino_core::AccessSettings::DEFAULT;
        if config.keep_access
            && let Some(t) = local_storage().and_then(|s| s.get_item(&access_key).ok().flatten())
        {
            access = trino_core::AccessSettings::parse_text(access, &t);
        }
        if let Some(forced) = &config.access {
            access = trino_core::AccessSettings::parse_text(access, forced);
        }
        platform.access.load(access);
        if let Some(secs) = config.unix {
            platform.pin_clock(secs);
        }
        // The player's key bindings (Bongo-Kart #183).
        let input_key = format!("trino-input:{}", config.save_name);
        let mut input = input;
        if config.keep_input
            && let Some(t) = local_storage().and_then(|s| s.get_item(&input_key).ok().flatten())
        {
            input.load_bindings(&t);
        }
        for p in 0..trino_core::MAX_PLAYERS as u8 {
            platform.rumble_support[p as usize] = input.rumble_support(p);
        }
        // Achievements and stats (issue #61): the packed state, every bit
        // and stat, base64 (the table isn't loaded yet; its indices are).
        let services_key = format!("trino-services:{}", config.save_name);
        if config.keep_services
            && let Some(t) = local_storage().and_then(|s| s.get_item(&services_key).ok().flatten())
            && let Some(bytes) = crate::b64::decode(&t)
            && let Ok((state, _)) = trino_core::AchievementState::unpack(&bytes)
        {
            platform.services.load(state);
        }
        let quality = crate::quality::WebQuality::new(
            &config.save_name,
            config.quality.clone(),
            config.keep_quality,
            !config.msaa,
        );
        let mut host = WebHost {
            renderer,
            audio: WebAudio::new(),
            input,
            platform,
            meter: FrameMeter::new(config.profile),
            boot_precompile: config.precompile,
            warm_pending: true,
            canvas,
            config,
            observed,
            applied: (0, 0),
            ladder: Ladder::default(),
            guard: Guard::Fine,
            retarget: false,
            resized: false,
            back_at: None,
            refilling: false,
            release: false,
            allocations: (0, 0),
            unasked: 0,
            question: None,
            losses,
            packs: Vec::new(),
            loose: Vec::new(),
            loose_fine: 0,
            texture_target,
            _observer: observer,
            closing: None,
            hidden: crate::closing::HideCalls::default(),
            updates: 0,
            frames: 0,
            last_audio: None,
            last_input: String::new(),
            last_buttons: 0,
            last_touches: String::new(),
            last_fingers: Default::default(),
            last_device: None,
            audio_key,
            audio_saved: trino_core::BusSettings::default(),
            access_key,
            services_key,
            input_key,
            quality,
        };
        host.sync_size();
        host.end_audio_state();
        Ok(host)
    }

    /// `running`, `suspended` (waiting for a gesture) or `none` (no Web
    /// Audio: silent).
    fn audio_state(&self) -> &'static str {
        match (self.audio.has_web_audio(), self.audio.running()) {
            (false, _) => "none",
            (true, true) => "running",
            (true, false) => "suspended",
        }
    }

    /// Publish the audio state at start (the banner and `__trino.info`).
    fn end_audio_state(&mut self) {
        let running = self.audio.running();
        crate::js::trino_audio_banner(!running);
        crate::js::trino_info("audio", self.audio_state());
        self.last_audio = Some(running);
    }

    /// Fetch `url` (an asset pack) and upload it. The groups it names are
    /// fetched from beside it when loaded.
    pub async fn load_pack(&mut self, url: &str) -> Result<LoadReport, String> {
        let bytes = fetch_pack(url).await?;
        self.set_groups_beside(url);
        let report = self.take_pack(&bytes).map_err(|e| format!("{url}: {e}"))?;
        // A pack that did not load is none to load again: a game may try
        // another address, and a lost context reads all of these.
        self.packs.push(url.to_string());
        self.settle_memory(&bytes).await?;
        Ok(report)
    }

    /// After a pack went up: whether the GPU had room, for it and for the
    /// targets made before. While it had none, smaller targets and the pack
    /// again.
    async fn settle_memory(&mut self, pack: &[u8]) -> Result<(), String> {
        // The first targets were refused already: smaller ones wait to be made.
        let mut short = matches!(self.guard, Guard::Drain(_));
        loop {
            if CONTEXT.with_borrow(|gl| gl.is_none()) {
                self.renderer.memory_answer().await;
            }
            let refused = self.refused();
            if !refused && !short {
                self.renderer.memory_is_fine();
                self.loose_fine = self.loose.len();
                return Ok(());
            }
            if !std::mem::take(&mut short)
                && let Some(cause) = self.no_room()
            {
                self.tell(cause);
                return Err(cause.error().into());
            }
            self.let_go();
            drain().await;
            self.guard = Guard::Fine;
            // (Its own question is this loop's.)
            self.resize();
            // The refused one may be of a pack that came as bytes before.
            for loose in &self.loose[self.loose_fine..] {
                crate::assets::put_back(loose, &mut self.renderer, self.texture_target)?;
            }
            crate::assets::put_back(pack, &mut self.renderer, self.texture_target)?;
        }
    }

    /// The GPU refused an allocation since the last call. WebGL2 says so to
    /// who asks and keeps the flag until then; the question waits for the GPU
    /// process, so it is not a per-frame one.
    fn refused(&self) -> bool {
        let mut refused = self.renderer.take_refused();
        CONTEXT.with_borrow(|gl| {
            let Some(gl) = gl else { return };
            // One flag per kind of error: a handful at most.
            for _ in 0..16 {
                match gl.get_error() {
                    WebGl2RenderingContext::NO_ERROR => break,
                    WebGl2RenderingContext::OUT_OF_MEMORY => refused = true,
                    _ => {}
                }
            }
        });
        refused && !context_lost()
    }

    /// Ask whether what was allocated fits (issue #287): after new targets
    /// and after a group. WebGPU's answer comes some frames later.
    fn ask_memory(&mut self) {
        self.unasked = 0;
        self.allocations = self.allocated();
        if self.question.is_none() {
            self.renderer.memory_asked();
        }
        if CONTEXT.with_borrow(|gl| gl.is_some()) {
            let refused = self.refused();
            self.answer(refused, self.up());
        } else if self.question.is_none() {
            let done = Rc::new(Cell::new(false));
            self.question = Some((done.clone(), self.up()));
            let answer = self.renderer.memory_answer();
            wasm_bindgen_futures::spawn_local(async move {
                answer.await;
                done.set(true);
            });
        }
        crate::js::trino_info("vram", &self.vram_line());
    }

    /// What a question asked now covers.
    fn up(&self) -> Asked {
        Asked {
            groups: self.platform.groups.fresh.len(),
            loose: self.loose.len(),
        }
    }

    /// [`WebConfig::keep_bundles`], from now on; `false` lets go of those kept.
    pub fn keep_bundles(&mut self, keep: bool) {
        self.platform.groups.bundles.set_keep(keep);
    }

    /// The renderer's textures, and its meshes, as numbers that change.
    fn allocated(&self) -> (u64, u64) {
        (
            self.renderer.allocations(),
            self.renderer.mesh_buffers_created(),
        )
    }

    /// `end_frame`'s share: ask when something new was allocated, and hear
    /// what WebGPU has to say.
    fn watch_memory(&mut self) {
        self.unasked += 1;
        let (targets, meshes) = self.allocated();
        let meshes = meshes != self.allocations.1 && self.unasked >= ASK_EVERY;
        // A group on its way asks when it is through.
        if (targets != self.allocations.0 || meshes)
            && self.platform.groups.bundles.table.loading() == 0
        {
            self.ask_memory();
        }
        if CONTEXT.with_borrow(|gl| gl.is_some()) {
            return;
        }
        if self.renderer.take_refused() {
            self.question = None;
            self.answer(true, Asked::default());
        } else if let Some((done, asked)) = &self.question
            && done.get()
        {
            let asked = *asked;
            self.question = None;
            self.answer(false, asked);
        }
    }

    fn answer(&mut self, refused: bool, asked: Asked) {
        if !refused {
            self.renderer.memory_is_fine();
            self.platform.groups.confirm(asked.groups);
            self.loose_fine = asked.loose;
            return;
        }
        if self.guard != Guard::Fine {
            // The frame that was refused its targets ran on: what it sent
            // again was refused too.
            self.renderer.forget_gpu_meshes();
            self.renderer.doubt_runtime_textures();
            return;
        }
        match self.no_room() {
            Some(cause) => self.guard = Guard::Failing(cause),
            None => self.guard = Guard::Drain(DRAIN_FRAMES),
        }
        // Which of them the GPU refused it doesn't say: all of them again.
        let g = &mut self.platform.groups;
        let loading = g.bundles.table.current_load();
        for id in std::mem::take(&mut g.fresh).into_iter().chain(loading) {
            g.reload(id);
        }
    }

    /// The next smaller targets, made once the old ones are gone; the cause
    /// to tell when these were the smallest.
    fn no_room(&mut self) -> Option<Cause> {
        let Some(fit) = self.ladder.shrink(self.renderer.scene_apart()) else {
            return Some(Cause::Memory);
        };
        crate::js::log(&format!(
            "warning: TRINO_MEMORY: the GPU refused an allocation: scene x{} canvas x{}; {}",
            fit.scene,
            fit.canvas,
            self.vram_line()
        ));
        self.renderer.set_memory_fit(fit.scene, fit.maps);
        self.renderer.forget_gpu_meshes();
        self.renderer.doubt_runtime_textures();
        self.retarget = true;
        self.release = true;
        None
    }

    /// The question of a renderer that took over: whether the GPU had room for
    /// everything put back. If not, the refused targets are gone and smaller
    /// ones are due; the cause when there are none.
    fn room_for_all(&mut self) -> Result<bool, (Cause, String)> {
        if !self.refused() {
            self.renderer.memory_is_fine();
            self.loose_fine = self.loose.len();
            return Ok(true);
        }
        if let Some(cause) = self.no_room() {
            return Err((cause, cause.error().into()));
        }
        self.let_go();
        Ok(false)
    }

    fn let_go(&mut self) {
        if std::mem::take(&mut self.release) {
            self.renderer.release_targets();
        }
    }

    /// Tell the page why the game stopped.
    fn tell(&mut self, cause: Cause) {
        self.guard = Guard::Failed(cause);
        let e = cause.error();
        crate::js::log(&format!("TRINO_TEST_FAIL:{e}; {}", self.vram_line()));
        crate::js::trino_error_overlay(e);
        failed(e, Some(cause));
        crate::js::trino_finish(false, Some(e.into()));
    }

    /// `TRINO_VRAM:` what the renderer holds on the GPU, and the most it held.
    pub fn vram_line(&self) -> String {
        let line = |v: trino_render_wgpu::VideoMemory| {
            format!(
                "{} (targets {} textures {} meshes {} buffers {})",
                v.total(),
                v.targets,
                v.textures,
                v.meshes,
                v.buffers
            )
        };
        let (now, peak) = (
            self.renderer.video_memory(),
            self.renderer.video_memory_peak(),
        );
        let fit = self.ladder.fit();
        let (bytes, meshes, us) = self.renderer.mesh_upload_burst();
        format!(
            "TRINO_VRAM: bytes={} peak={} canvas={}x{} fit={}/{} mesh_burst={bytes}b/{meshes}/{us}us \
             ram=(meshes {} bundles {})",
            line(now),
            line(peak),
            self.applied.0,
            self.applied.1,
            fit.scene,
            fit.canvas,
            self.renderer.mesh_copies(),
            self.platform.groups.bundles.held_bytes()
        )
    }

    /// Try the full size again: the game let go of something big (a level it
    /// left) after the GPU had refused some targets.
    pub fn retry_full_size(&mut self) {
        if self.ladder != Ladder::default() && self.guard == Guard::Fine {
            self.ladder = Ladder::default();
            self.renderer.set_memory_fit(1.0, 1.0);
            self.retarget = true;
        }
    }

    /// Fetch the groups' bundles from beside the pack at `url` from now on
    /// ([`WebHost::load_pack`] sets it to the pack's own). Returns the one
    /// before.
    pub fn set_groups_beside(&mut self, url: &str) -> Option<String> {
        let bundles = &mut self.platform.groups.bundles;
        let before = bundles.pack_url().map(String::from);
        bundles.set_pack_url(url);
        before
    }

    /// The asset groups' frame (issue #56): free what the game unloaded,
    /// decode and upload downloaded groups for `Caps::load_budget_us`. Call
    /// once per frame, before the game's update.
    pub fn pump_groups(&mut self) {
        crate::groups::pump(
            &mut self.renderer,
            &mut self.audio,
            &mut self.platform,
            self.texture_target,
        );
        if !self.platform.groups.fresh.is_empty() {
            self.ask_memory();
        }
    }

    /// Upload an asset pack already in memory. Its mix (if any) sets the
    /// buses, then the player's stored volumes win over it; the first
    /// pack's quality presets start the quality. The host keeps a copy of
    /// `bytes`, to upload them again after a lost context or a refusal of the
    /// GPU: a pack with an address ([`load_pack`](Self::load_pack)) needs none.
    pub fn load_pack_bytes(&mut self, bytes: &[u8]) -> Result<LoadReport, String> {
        let report = self.take_pack(bytes)?;
        self.loose.push(Rc::new(bytes.to_vec()));
        Ok(report)
    }

    fn take_pack(&mut self, bytes: &[u8]) -> Result<LoadReport, String> {
        let report = crate::assets::load(
            bytes,
            &mut self.renderer,
            &mut self.audio,
            &mut self.platform,
        )?;
        crate::js::log(&report.line(self.texture_target));
        let stored = local_storage()
            .and_then(|s| s.get_item(&self.audio_key).ok().flatten())
            .and_then(|t| crate::sound::settings_from_text(&t));
        if let Some(s) = stored {
            s.apply(&mut self.audio);
        }
        self.audio_saved = self.audio.bus_settings();
        self.quality.begin(&mut self.renderer, &mut self.platform);
        Ok(report)
    }

    /// An animation frame at `now` (ms) runs the game (else it draws the
    /// calibration, or the frame cap skips it).
    pub fn frame_due(&mut self, now: f64) -> bool {
        let due = self
            .quality
            .tick(&mut self.renderer, &mut self.platform, now);
        // The settings are the run's now (the preset's MSAA, the
        // calibration's pick): what `CURRENT` means is known.
        if due && let Some(request) = self.boot_precompile.take() {
            // (A game may have asked for passes of its own before `run`.)
            self.renderer.precompile_default(&request);
        }
        due
    }

    /// `TRINO_FRAME:` for `scene`, with the quality.
    pub fn frame_line(&mut self, scene: &str) -> String {
        self.quality.report(&self.renderer, &mut self.meter);
        self.meter.line(scene)
    }

    /// `TRINO_AUDIO:` — what the audio holds and does (the PC runner's
    /// line, plus the context's state).
    pub fn audio_line(&self) -> String {
        let s = trino_core::Audio::audio_stats(&self.audio);
        format!(
            "TRINO_AUDIO: state={} rate={} resident_bytes={} voices={} streams={} \
             stream_bytes={} underruns={} streamed_frames={}",
            self.audio.state(),
            self.audio.sample_rate(),
            s.resident_bytes,
            s.voices,
            s.streams,
            s.stream_bytes,
            s.underruns,
            s.streamed_frames
        )
    }

    /// The game's picture size (the renderer's internal resolution).
    pub fn screen(&self) -> Vec2 {
        let (w, h) = self.renderer.internal_size();
        Vec2::new(w as f32, h as f32)
    }

    /// Apply a canvas resize: the canvas's backing store, the surface, and
    /// on the native-like profiles the picture (the output over the pixel
    /// scale). Returns the new picture size when it changed.
    pub fn sync_size(&mut self) -> Option<Vec2> {
        if self.resize() {
            self.ask_memory();
        }
        std::mem::take(&mut self.resized).then(|| self.screen())
    }

    /// Targets of the size the canvas has now, when it is another one or they
    /// were refused. Whether there was anything to do.
    fn resize(&mut self) -> bool {
        // `retarget` stays set: the gate makes them once the old ones are gone.
        if !self.guard.may_retarget() {
            return false;
        }
        let changed = self.apply_size();
        self.resized |= changed == Some(true);
        changed.is_some()
    }

    /// [`sync_size`](Self::sync_size) without the question: `None` when there
    /// was nothing to do, else whether the picture's size changed.
    fn apply_size(&mut self) -> Option<bool> {
        let fit = self.ladder.fit().canvas;
        let size = scaled(self.observed.get(), fit);
        // Targets the GPU refused are made again at any size.
        if size == self.applied && !self.retarget {
            return None;
        }
        let refused = std::mem::take(&mut self.retarget);
        // The picture moves under the fingers: they are cancelled.
        if self.applied != (0, 0) {
            self.input.cancel_touches();
        }
        self.applied = size;
        self.canvas.set_width(size.0.max(1));
        self.canvas.set_height(size.1.max(1));
        self.renderer.resize(size.0.max(1), size.1.max(1));
        {
            let dpr = density(fit);
            let mut s = self.input.shared.borrow_mut();
            s.canvas_px = (size.0 as f64, size.1 as f64);
            s.dpr = dpr;
            // A phone's notch and home bar (`Renderer::safe_area`): they
            // move with the orientation, which resizes the canvas.
            let css = crate::js::trino_safe_area(&self.canvas);
            let mut window = [0.0f32; 4];
            for (i, v) in window.iter_mut().enumerate() {
                *v = (css.get(i as u32).as_f64().unwrap_or(0.0) * dpr) as f32;
            }
            self.renderer.set_window_safe_area(window);
        }
        let before = self.renderer.internal_size();
        if self.config.profile.is_native() {
            let (w, h, _) = native_internal(size, self.config.pixel_scale);
            self.renderer.set_internal_size(w, h);
        } else if refused {
            self.renderer.rebuild_targets();
        }
        self.publish_display();
        Some(self.renderer.internal_size() != before)
    }

    fn publish_display(&mut self) {
        let (w, h) = self.renderer.internal_size();
        let fullscreen = web_sys::window()
            .and_then(|w| w.document())
            .and_then(|d| d.fullscreen_element())
            .is_some();
        let screen = web_sys::window()
            .and_then(|w| w.screen().ok())
            .map_or((0, 0), |s| {
                (
                    s.width().unwrap_or(0) as u16,
                    s.height().unwrap_or(0) as u16,
                )
            });
        self.platform.display = Some(DisplayInfo {
            settings: DisplaySettings {
                fullscreen,
                window_w: self.applied.0 as u16,
                window_h: self.applied.1 as u16,
                pixel_scale: self.config.pixel_scale as u8,
                ui_scale: 0,
            },
            output: (self.applied.0 as u16, self.applied.1 as u16),
            monitor: screen,
            screen: (w as u16, h as u16),
            pixel_scale: native_internal(self.applied, self.config.pixel_scale).2 as u8,
        });
    }

    /// Ask the browser for fullscreen on the canvas (it needs a gesture:
    /// a key or click handler's frame).
    pub fn set_fullscreen(&self, on: bool) {
        let document = web_sys::window().and_then(|w| w.document());
        if on {
            if let Err(e) = self.canvas.request_fullscreen() {
                crate::js::log(&format!("warning: fullscreen refused: {e:?}"));
            }
        } else if let Some(d) = document
            && d.fullscreen_element().is_some()
        {
            d.exit_fullscreen();
        }
    }

    /// Hide the cursor and move a virtual pointer by the mouse's deltas
    /// (3D navigation); Escape gives the cursor back (the browser's rule).
    pub fn request_pointer_lock(&self) {
        self.input.request_pointer_lock(&self.canvas);
    }

    /// Apply a [`trino_core::CursorAction`] to the browser canvas.
    fn apply_cursor_action(&self, action: trino_core::CursorAction) {
        use trino_core::LockAction;
        let style_val = if action.visible { "" } else { "none" };
        match action.lock {
            LockAction::Keep => {
                let _ = self.canvas.style().set_property("cursor", style_val);
            }
            LockAction::Release => {
                if crate::input::locked_to(&self.canvas)
                    && let Some(d) = web_sys::window().and_then(|w| w.document())
                {
                    d.exit_pointer_lock();
                }
                let _ = self.canvas.style().set_property("cursor", style_val);
            }
            LockAction::Acquire => {
                let _ = self.canvas.style().set_property("cursor", style_val);
                self.input.request_pointer_lock(&self.canvas);
            }
        }
        crate::js::trino_info("cursor", self.platform.cursor.effective().label());
    }

    /// What the game reads through `Platform` and the page owns: the
    /// display density (`devicePixelRatio`, which a zoom or another monitor
    /// changes) and the player's last gesture (`open_url`'s rule). Once a
    /// frame, before the game's update; [`poll_players`](Self::poll_players)
    /// does it, a host that doesn't poll calls it itself.
    pub fn publish_host_services(&mut self) {
        let ratio = density(self.ladder.fit().canvas);
        self.platform.density = trino_core::density::sanitize(ratio as f32);
        let at = self.input.shared.borrow().gesture_at_us;
        self.platform.gesture.note(at);
        self.platform.focused = self.input.take_focused();
        self.platform.cursor.set_focused(self.platform.focused);
        for locked in self.input.take_pointer_lock_events() {
            self.platform.cursor.on_pointer_lock_change(locked);
        }
        if self.input.take_pointer_lock_denied() {
            self.platform.cursor.on_lock_denied();
        }
        if self.input.take_cursor_gesture() {
            self.platform.cursor.on_user_gesture();
        }
        if let Some(action) = self.platform.cursor.take_action() {
            self.apply_cursor_action(action);
        }
        self.platform.touch_screen |= self.input.has_touch();
    }

    /// The frame's input: gestures unlock audio, the pointer maps to game
    /// pixels. Player 0 of [`poll_players`](Self::poll_players).
    pub fn poll_input(&mut self) -> trino_core::InputState {
        self.poll_players().players[0]
    }

    /// Every local player this frame (issue #67): the game's seat requests
    /// applied, the keyboard and pads folded by seat, published to the
    /// platform (`Platform::players`).
    pub fn poll_players(&mut self) -> trino_core::PlayersInput {
        use trino_core::Input as _;
        if self.input.take_gesture() {
            self.audio.unlock();
        }
        self.publish_host_services();
        self.input
            .frame_pointer(|x, y| self.renderer.window_to_pointer(x, y));
        self.input.frame_touches(|at, screen| {
            self.renderer
                .window_to_touch(at.x as f64, at.y as f64, screen)
        });
        while let Some(r) = self.platform.players.take_request() {
            self.input.seats.apply(r);
        }
        for r in std::mem::take(&mut self.platform.key_requests) {
            self.input.apply_key_request(r);
        }
        let players = self.input.poll_players();
        (self.platform.key_labels, self.platform.capturing) = self.input.key_bindings();
        self.platform.players.publish(&self.input.seats);
        let state = players.players[0];
        self.platform.input = Some(InputInfo {
            gamepad: self.input.gamepad_status(),
            capturing: None,
        });
        self.platform.pad_name = self.input.gamepad_name();
        self.platform.pad_family = self.input.gamepad_family();
        // What the game sees, for the harness (and anyone debugging input
        // in devtools: `__trino.info.input`).
        let held: Vec<String> = trino_core::Button::ALL
            .iter()
            .filter(|b| state.is_down(**b))
            .map(|b| format!("{b:?}"))
            .collect();
        let cancelled = if state.pointer_cancelled() {
            " cancelled"
        } else {
            ""
        };
        let lost = if self.platform.focused {
            ""
        } else {
            " unfocused"
        };
        let summary = format!(
            "{} stick={},{} pointer={}{cancelled}{lost}",
            held.join("+"),
            state.stick.x,
            state.stick.y,
            state
                .pointer
                .map_or("none".into(), |p| format!("{:.0},{:.0}", p.x, p.y))
        );
        // For the harness too: `__trino.info.device`.
        use trino_core::Platform as _;
        let device = (self.platform.has_touch_screen(), self.platform.is_mobile());
        if self.last_device != Some(device) {
            let text = format!("touch={} mobile={}", device.0 as u8, device.1 as u8);
            crate::js::trino_info("device", &text);
            self.last_device = Some(device);
        }
        // `__trino.info.buttons`, on a change: which are down (bit 0 is
        // `Primary`), and where.
        if state.pointer_bits() != self.last_buttons {
            self.last_buttons = state.pointer_bits();
            let at = state.pointer.unwrap_or_default();
            let text = format!("{} {:.0},{:.0}", self.last_buttons, at.x, at.y);
            crate::js::trino_info("buttons", &text);
        }
        if summary != self.last_input {
            crate::js::trino_info("input", &summary);
            self.last_input = summary;
        }
        // The fingers, written only when they change: nothing to format
        // for a game nobody touches.
        let fingers = (state.pointer_source(), state.touches().len());
        if fingers.1 > 0 || fingers != self.last_fingers {
            let mut text = format!("{:?}", fingers.0);
            for t in state.touches() {
                text += &format!(
                    " {}:{:?}@{:.0},{:.0}",
                    t.id, t.phase, t.position.x, t.position.y
                );
            }
            if text != self.last_touches {
                crate::js::trino_info("touches", &text);
                self.last_touches = text;
            }
            self.last_fingers = fingers;
        }
        players
    }

    /// Call `f` when the page is hidden or left, best effort (issue #221):
    /// the game's `Game::closing` and what else must be written now. The
    /// page may come back and its frames go on. Never before the first
    /// [`note_update`](Self::note_update), which a host with its own frame
    /// must call. Before [`run`].
    pub fn on_closing(&mut self, f: impl FnMut(&mut WebHost) + 'static) {
        self.closing = Some(Box::new(f));
    }

    /// The game got an update with this host's platform: only then may it be
    /// told that the page is going, since it reads its save there. After each
    /// one; not after an online frame, which plays without a save.
    /// [`run_game`] does it.
    pub fn note_update(&mut self) {
        self.updates += 1;
    }

    /// The page is going: once per disappearance, whatever the browser
    /// tells of it (`visibilitychange`, then `pagehide`).
    fn page_hidden(&mut self) {
        if !self.hidden.hide(self.updates) {
            return;
        }
        if let Some(mut f) = self.closing.take() {
            f(self);
            self.closing = Some(f);
            self.persist();
            crate::js::trino_info("closing", &self.hidden.count().to_string());
        }
    }

    /// Store what the player and the game changed: volumes, accessibility,
    /// achievements.
    fn persist(&mut self) {
        // The game changed the player's volumes (its options): store them.
        let now = self.audio.bus_settings();
        if now != self.audio_saved {
            self.audio_saved = now;
            if let Some(s) = local_storage() {
                let _ = s.set_item(&self.audio_key, &crate::sound::settings_to_text(&now));
            }
        }
        // The game changed the player's accessibility settings: store them.
        if let Some(a) = self.platform.access.take_change()
            && self.config.keep_access
            && let Some(s) = local_storage()
        {
            let mut text = String::new();
            let _ = a.write_text(&mut text);
            let _ = s.set_item(&self.access_key, &text);
        }
        // Achievements or stats changed: store them (not in a self-test or a
        // smoke run, like the accessibility settings).
        if let Some(state) = self.platform.services.take_change()
            && self.config.keep_services
            && let Some(s) = local_storage()
        {
            use trino_core::services::{MAX_ACHIEVEMENTS, MAX_STATS};
            let mut buf =
                [0u8; trino_core::AchievementState::packed_len(MAX_ACHIEVEMENTS, MAX_STATS)];
            let n = state.pack(MAX_ACHIEVEMENTS, MAX_STATS, &mut buf);
            let _ = s.set_item(&self.services_key, &crate::b64::encode(&buf[..n]));
        }
    }

    /// Per-frame housekeeping after the game ran: audio (streams, voices,
    /// ducks, the player's volumes) and the banner, the game's display and
    /// quality requests, the frame meter.
    pub fn end_frame(&mut self) {
        self.audio.poll();
        // The frame's rumble to the pads, and what they can do (Bongo-Kart
        // #180).
        while let Some((player, r, ms)) = self.platform.rumble.take_sent() {
            self.input.rumble(player, r, ms);
        }
        for p in 0..trino_core::MAX_PLAYERS as u8 {
            self.platform.rumble_support[p as usize] = self.input.rumble_support(p);
        }
        // A rebind completed or the game changed the bindings: store them.
        if let Some(text) = self.input.take_bindings_change()
            && self.config.keep_input
            && let Some(s) = local_storage()
        {
            let _ = s.set_item(&self.input_key, &text);
        }
        self.persist();
        let running = self.audio.running();
        if self.last_audio != Some(running) {
            crate::js::trino_audio_banner(!running);
            crate::js::trino_info("audio", self.audio_state());
            self.last_audio = Some(running);
        }
        self.frames += 1;
        if self.frames == 1 {
            loading("ready", None);
        }
        crate::js::trino_info("frames", &self.frames.to_string());
        if let Some(req) = self.platform.take_display_request() {
            self.set_fullscreen(req.fullscreen);
        }
        if let Some(action) = self.platform.cursor.take_action() {
            self.apply_cursor_action(action);
        }
        self.quality
            .end_frame(&mut self.renderer, &mut self.platform);
        self.meter.record(
            &Renderer::stats(&self.renderer),
            &self.renderer.pc_gpu_rejects(),
        );
        self.platform.groups.sample();
        self.meter
            .record_memory(&trino_core::Platform::memory(&self.platform));
        self.meter
            .record_pipes(self.renderer.frame_times().pipelines);
        self.meter.record_post(
            self.renderer.frame_times().post_passes,
            self.renderer.frame_times().bloom_levels,
        );
        // The boot warm-up: say once what it built.
        let warm = self.renderer.precompile_status();
        if self.warm_pending && self.boot_precompile.is_none() && warm.is_done() {
            self.warm_pending = false;
            crate::js::log(&format!(
                "TRINO_PRECOMPILE: {} passes by frame {} ({} ms)",
                warm.total,
                self.frames,
                warm.elapsed_us / 1000
            ));
        }
        self.watch_memory();
    }

    /// Before an animation frame at `now` (ms): whether the game may draw.
    /// Not on a lost context, nor between two sets of targets.
    fn gate(&mut self, now: f64) -> Gate {
        let gl = CONTEXT.with_borrow(|gl| gl.is_some());
        let mut lost = context_lost();
        // WebGPU's device goes for good; its canvas takes a new one at once.
        let mut losses = self.losses.get();
        let playing = matches!(self.guard, Guard::Fine | Guard::Drain(_));
        if !gl && playing && self.renderer.device_lost() {
            losses.hear();
            lost = true;
        }
        if playing && (lost || losses.news()) {
            crate::js::log("warning: context lost: waiting for the browser to give it back");
            crate::js::trino_info("context", "lost");
        }
        let gate = self.guard.frame(now, lost, &mut losses);
        if gate == Gate::Wait && matches!(self.guard, Guard::Drain(_)) {
            self.let_go();
        }
        // Played on for a while since: the next loss is a new story.
        if gate == Gate::Run && losses.count() > 0 {
            let since = *self.back_at.get_or_insert(now);
            if now - since > CALM_MS {
                losses.calm();
            }
        } else {
            self.back_at = None;
        }
        self.losses.set(losses);
        // The next targets before anything draws, the calibration too.
        if gate == Gate::Run && self.retarget && self.resize() {
            // Any of those the GPU was not known to have room for may be the
            // refused one (the groups load again by themselves).
            for pack in &self.loose[self.loose_fine..] {
                let put = crate::assets::put_back(pack, &mut self.renderer, self.texture_target);
                if let Err(e) = put {
                    crate::js::log(&format!("warning: a pack to upload again: {e}"));
                }
            }
            self.ask_memory();
        }
        gate
    }
}

/// Frames between two questions about meshes at least: a level puts them up
/// over many frames, and a question waits for the GPU process.
const ASK_EVERY: u32 = 30;

/// Device pixels of the canvas's store per CSS pixel, at `fit`.
fn density(fit: f32) -> f64 {
    web_sys::window().map_or(1.0, |w| w.device_pixel_ratio()) * f64::from(fit)
}

fn webgl2(canvas: &HtmlCanvasElement) -> Option<WebGl2RenderingContext> {
    // `null` on a canvas that has a WebGPU context.
    canvas.get_context("webgl2").ok()??.dyn_into().ok()
}

fn context_lost() -> bool {
    CONTEXT.with_borrow(|gl| gl.as_ref().is_some_and(|gl| gl.is_context_lost()))
}

/// Count the canvas's lost contexts, and ask for each one back: a browser
/// restores only a context whose loss was handled.
fn listen_for_losses(canvas: &HtmlCanvasElement) -> Rc<Cell<Losses>> {
    let losses = Rc::new(Cell::new(Losses::default()));
    let seen = losses.clone();
    let f = Closure::<dyn FnMut(web_sys::Event)>::new(move |e: web_sys::Event| {
        e.prevent_default();
        let mut l = seen.get();
        l.hear();
        seen.set(l);
    });
    let _ = canvas.add_event_listener_with_callback("webglcontextlost", f.as_ref().unchecked_ref());
    f.forget();
    losses
}

/// Frames a mesh is on the GPU, and nothing on the CPU reads it, before the
/// page lets go of its copy ([`WebConfig::release_meshes`]).
const RELEASE_FRAMES: u32 = 120;

/// What a page's renderer gets before its first asset.
fn set_up(renderer: &mut PcRenderer, config: &WebConfig) {
    renderer.set_memory_policy(MemoryPolicy {
        release_meshes: config.release_meshes.then_some(RELEASE_FRAMES),
        idle_targets: config.idle_targets,
        ..MemoryPolicy::SAVE
    });
    renderer.set_mesh_upload_budget(config.mesh_upload_budget);
    renderer.watch_memory();
    renderer.set_msaa(config.msaa);
    renderer.set_cvd_view(config.cvd);
    if let Some((view, range)) = config.view {
        if let Some(spread) = range {
            renderer.set_debug_view_spread(view, spread);
        }
        if !renderer.set_debug_view(view) {
            let key = view.key();
            crate::js::log(&format!("warning: ?view=: no view `{key}` on this GPU"));
        } else if view.is_active() {
            let says = trino_render_wgpu::view_says(view, renderer.debug_view_spread(view));
            crate::js::log(&format!("?view=: {says}"));
        }
    }
}

/// The context is back, empty (issue #287): a new renderer on it that goes on
/// for the old one (`PcRenderer::take_over`), with the packs and groups the
/// page holds. Their bytes come from where they came the first time, the
/// browser's own cache when it kept them. What the game wrote itself
/// (`Renderer::write_texture`) reads as not held, so it writes it again; the
/// pictures of its render targets are gone until it draws them again.
async fn restore(host: Rc<RefCell<WebHost>>) -> Result<(), (Cause, String)> {
    let lost = |e: String| (Cause::ContextLost, e);
    let (canvas, config, size) = {
        let h = host.borrow();
        let size = scaled(h.observed.get(), h.ladder.fit().canvas);
        (h.canvas.clone(), h.config.clone(), size)
    };
    let webgl2 = CONTEXT.with_borrow(|gl| gl.is_some());
    let backend = if webgl2 {
        WebBackend::WebGl2
    } else {
        WebBackend::WebGpu
    };
    let renderer = PcRenderer::new_canvas(canvas, size.0, size.1, config.profile, backend)
        .await
        .map_err(|e| lost(format!("renderer: {e}")))?;
    renderer.watch_memory();
    {
        let h = &mut *host.borrow_mut();
        let old = std::mem::replace(&mut h.renderer, renderer);
        h.renderer.take_over(old);
        h.texture_target = TextureTarget::of(&h.renderer);
        // Lost once more with the same content: less of it.
        if h.losses.get().count() > 1 {
            h.ladder.shrink(h.renderer.scene_apart());
        }
        let fit = h.ladder.fit();
        h.renderer.set_memory_fit(fit.scene, fit.maps);
        h.question = None;
        h.release = false;
        h.retarget = true;
        // Half of it went up on the old one.
        let groups = &mut h.platform.groups;
        if let Some(g) = groups.bundles.table.current_load() {
            groups.reload(g);
        }
    }
    // Until the GPU had room for all of it, like a page that starts.
    loop {
        // (The game's next `sync_size` answers with the size it has.)
        host.borrow_mut().resize();
        put_all_back(&host).await.map_err(lost)?;
        host.borrow_mut().renderer.memory_asked();
        if !webgl2 {
            let answer = host.borrow().renderer.memory_answer();
            answer.await;
        }
        if host.borrow_mut().room_for_all()? {
            break;
        }
        drain().await;
    }
    crate::js::log(&format!(
        "TRINO_MEMORY: context restored ({} of {} losses)",
        host.borrow().losses.get().count(),
        MAX_LOSSES
    ));
    crate::js::trino_info("context", "restored");
    Ok(())
}

/// Let the browser free what the renderer let go of.
async fn drain() {
    for _ in 0..DRAIN_FRAMES {
        next_paint().await;
    }
}

/// The renderer's assets of every pack and resident group, uploaded again.
async fn put_all_back(host: &Rc<RefCell<WebHost>>) -> Result<(), String> {
    let (packs, loose, groups, target, tier) = {
        let h = host.borrow();
        let bundles = &h.platform.groups.bundles;
        let resident: Vec<_> = bundles
            .table
            .iter()
            .filter(|(g, s)| *s == trino_core::LoadState::Ready && *g != trino_core::GroupId::BOOT)
            .filter_map(|(g, _)| Some((g, bundles.url(g)?)))
            .collect();
        (
            h.packs.clone(),
            h.loose.clone(),
            resident,
            h.texture_target,
            trino_core::Platform::hw_tier(&h.platform),
        )
    };
    for url in &packs {
        let bytes = fetch_with(url, Cache::Kept, None).await?;
        crate::assets::put_back(&bytes, &mut host.borrow_mut().renderer, target)?;
    }
    for bytes in &loose {
        crate::assets::put_back(bytes, &mut host.borrow_mut().renderer, target)?;
    }
    for (g, url) in groups {
        let bytes = fetch_with(&url, Cache::Kept, None).await?;
        crate::groups::put_back(&mut host.borrow_mut().renderer, g, bytes, tier, target)?;
    }
    Ok(())
}

/// Read the meshes `wanted` again and hand them to the renderer: something on
/// the CPU asked for them after the page let go of its copy.
async fn refill(host: Rc<RefCell<WebHost>>, wanted: Vec<trino_core::ModelId>) {
    let (packs, groups, tier) = {
        let h = host.borrow();
        (
            h.packs.clone(),
            h.platform.groups.sources(&wanted),
            trino_core::Platform::hw_tier(&h.platform),
        )
    };
    let mut found = Vec::new();
    for (g, url) in groups {
        let bytes = fetch_with(&url, Cache::Kept, None).await;
        let read = bytes.and_then(|b| {
            crate::bundles::assets(g, b, tier, |a| {
                let id = trino_core::ModelId(a.id);
                if a.kind == trino_core::bundle::EntryKind::Model && wanted.contains(&id) {
                    found.push((id, a.bytes));
                }
                Ok(())
            })
        });
        if let Err(e) = read {
            crate::js::log(&format!("warning: a mesh wanted again: {e}"));
        }
    }
    for url in packs {
        if wanted.iter().all(|w| found.iter().any(|(id, _)| id == w)) {
            break;
        }
        match fetch_with(&url, Cache::Kept, None).await {
            Ok(b) => found.extend(crate::assets::models(&b, &wanted)),
            Err(e) => crate::js::log(&format!("warning: a mesh wanted again: {e}")),
        }
    }
    let all = found.len() >= wanted.len();
    for (id, bytes) in found {
        host.borrow_mut().renderer.refill_mesh(id, bytes);
    }
    if !all {
        // Asked for again by the next frame that reads it: not at once.
        sleep(REFILL_RETRY_MS).await;
    }
    host.borrow_mut().refilling = false;
}

/// Between two tries to read a mesh again, ms.
const REFILL_RETRY_MS: i32 = 3000;

/// Fetch `url`'s bytes.
pub async fn fetch(url: &str) -> Result<Vec<u8>, String> {
    fetch_with(url, Cache::Default, None).await
}

/// Tell the page how the load goes (`trino_loading` in `glue.js`).
fn loading(phase: &str, at: Option<crate::progress::Progress>) {
    let (loaded, total) = at.map_or((0, None), |p| (p.loaded, p.total));
    crate::js::trino_loading(
        phase,
        loaded as f64,
        total.map_or(f64::NAN, |t| t as f64),
        None,
        None,
    );
}

/// Tell it that there is no game (any more).
fn failed(error: &str, cause: Option<Cause>) {
    crate::js::trino_loading(
        "failed",
        0.0,
        f64::NAN,
        Some(error.into()),
        cause.map(|c| c.key().into()),
    );
}

/// [`fetch`], telling the page about each chunk (issue #201).
async fn fetch_pack(url: &str) -> Result<Vec<u8>, String> {
    let mut at = None;
    let bytes = read(url, Cache::Default, None, |p| {
        loading("download", Some(p));
        at = Some(p);
    })
    .await?;
    if let Some(mut at) = at {
        at.finish();
        loading("download", Some(at));
    }
    loading("prepare", None);
    // Let the page draw its full bar: what comes next holds the thread.
    next_paint().await;
    Ok(bytes)
}

/// `url`'s bytes, straight from the network's chunks into the memory they stay
/// in: no whole second copy in the page's own heap. `step` hears of each.
async fn read(
    url: &str,
    cache: Cache,
    stop: Option<&web_sys::AbortSignal>,
    mut step: impl FnMut(crate::progress::Progress),
) -> Result<Vec<u8>, String> {
    let resp = respond(url, cache, stop).await?;
    let header = |name: &str| resp.headers().get(name).ok().flatten();
    let mut at = crate::progress::Progress::new(
        header("content-length").as_deref(),
        header("content-encoding").as_deref(),
    );
    step(at);
    // Room for it all at once; a size nobody would download is not believed.
    let mut bytes = Vec::with_capacity(at.total.unwrap_or(0).min(64 << 20) as usize);
    if let Some(body) = resp.body() {
        let reader: web_sys::ReadableStreamDefaultReader = body
            .get_reader()
            .dyn_into()
            .map_err(|_| format!("{url}: its body can't be read"))?;
        let read = |e: JsValue| format!("{url}: {e:?}");
        loop {
            let part = wasm_bindgen_futures::JsFuture::from(reader.read())
                .await
                .map_err(read)?;
            let get = |key: &str| js_sys::Reflect::get(&part, &key.into()).map_err(read);
            if get("done")?.is_truthy() {
                break;
            }
            let chunk: js_sys::Uint8Array = get("value")?.dyn_into().map_err(read)?;
            let from = bytes.len();
            bytes.resize(from + chunk.length() as usize, 0);
            chunk.copy_to(&mut bytes[from..]);
            at.add(chunk.length() as u64);
            step(at);
        }
    }
    Ok(bytes)
}

/// Come back after the page had a chance to paint. A timer, not an animation
/// frame: a hidden tab gets none and would never finish loading.
async fn next_paint() {
    sleep(20).await;
}

async fn sleep(ms: i32) {
    let wait = js_sys::Promise::new(&mut |resolve, _| {
        if let Some(w) = web_sys::window() {
            let _ = w.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, ms);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(wait).await;
}

/// [`fetch`], from the browser's HTTP cache, past it (and it keeps the new
/// answer), or as the browser likes.
pub(crate) async fn fetch_with(
    url: &str,
    cache: Cache,
    stop: Option<&web_sys::AbortSignal>,
) -> Result<Vec<u8>, String> {
    read(url, cache, stop, |_| {}).await
}

/// The server's answer to `url`, an error when it isn't a good one.
async fn respond(
    url: &str,
    cache: Cache,
    stop: Option<&web_sys::AbortSignal>,
) -> Result<web_sys::Response, String> {
    let window = web_sys::window().ok_or("no window")?;
    let init = web_sys::RequestInit::new();
    init.set_signal(stop);
    match cache {
        Cache::Default => {}
        Cache::Kept => init.set_cache(web_sys::RequestCache::ForceCache),
        Cache::Skip => init.set_cache(web_sys::RequestCache::Reload),
    }
    let resp = wasm_bindgen_futures::JsFuture::from(window.fetch_with_str_and_init(url, &init))
        .await
        .map_err(|e| format!("{url}: {e:?}"))?;
    let resp: web_sys::Response = resp.dyn_into().map_err(|_| format!("{url}: no response"))?;
    if !resp.ok() {
        return Err(format!("{url}: HTTP {}", resp.status()));
    }
    Ok(resp)
}

/// What a frame closure wants next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Continue,
    Stop,
}

/// Call `frame(host, dt)` once per animation frame the game runs (`dt` in
/// seconds since its last, at most [`WebConfig::max_dt`]) until it returns
/// [`Flow::Stop`]. The quality's calibration and frame cap take some
/// frames ([`WebHost::frame_due`]).
pub fn run(host: WebHost, mut frame: impl FnMut(&mut WebHost, f32) -> Flow + 'static) {
    // `build web --trace` (issue #62): the engine's zones as TRINO_TRACE
    // lines on the console (every 120 frames) and as `performance.measure`
    // entries the browser's profiler shows.
    let mut trace = trace::start();
    let host = Rc::new(RefCell::new(host));
    listen_for_the_end(&host);
    let last = Rc::new(Cell::new(None::<f64>));
    let tick: Rc<RefCell<Option<FrameCallback>>> = Rc::new(RefCell::new(None));
    let again = tick.clone();
    *tick.borrow_mut() = Some(Closure::<dyn FnMut(f64)>::new(move |now: f64| {
        let mut h = host.borrow_mut();
        let gate = h.gate(now);
        match gate {
            Gate::Run => {}
            Gate::Wait => {}
            Gate::Restore => {
                let host = host.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    let made = restore(host.clone()).await;
                    let h = &mut *host.borrow_mut();
                    if let Err((_, e)) = &made {
                        crate::js::log(&format!("warning: {e}"));
                    }
                    let lost = context_lost();
                    let why = h.guard.restored(made.is_ok(), lost, &h.losses.get());
                    if let Some(why) = why {
                        h.tell(made.err().map_or(why, |(cause, _)| cause));
                    }
                });
            }
            Gate::Fail(cause) => {
                h.tell(cause);
                return;
            }
        }
        // Nothing drew meanwhile: the wait is no long frame of the game's.
        if gate != Gate::Run {
            last.set(None);
        }
        let flow = if gate == Gate::Run && h.frame_due(now) {
            let elapsed = last
                .get()
                .map_or(1.0 / 60.0, |t| ((now - t) / 1000.0) as f32)
                .max(0.0);
            let dt = trino_core::frame_time::frame_dt(elapsed, h.config.max_dt);
            h.platform.frame_seconds = Some(elapsed);
            // For the harness, and anyone wondering where the time went.
            if dt < elapsed {
                crate::js::trino_info("long_frame", &format!("{elapsed:.3} -> {dt:.3}"));
            }
            last.set(Some(now));
            let flow = frame(&mut h, dt);
            if let Some(t) = &mut trace {
                t.frame();
                if flow == Flow::Stop {
                    t.flush();
                }
            }
            flow
        } else {
            Flow::Continue
        };
        let changes = h.renderer.take_mesh_changes();
        if !changes.is_empty() {
            for (id, bytes) in changes {
                h.platform.groups.mesh_changed(id, bytes);
            }
            crate::js::trino_info("vram", &h.vram_line());
        }
        if !h.refilling {
            let wanted = h.renderer.take_wanted_meshes();
            if !wanted.is_empty() {
                h.refilling = true;
                wasm_bindgen_futures::spawn_local(refill(host.clone(), wanted));
            }
        }
        drop(h);
        if flow == Flow::Continue
            && let Some(cb) = again.borrow().as_ref()
            && let Some(w) = web_sys::window()
        {
            let _ = w.request_animation_frame(cb.as_ref().unchecked_ref());
        }
    }));
    if let Some(w) = web_sys::window() {
        let _ = w.request_animation_frame(tick.borrow().as_ref().unwrap().as_ref().unchecked_ref());
    }
    // The closure lives as long as the page.
    std::mem::forget(tick);
}

/// Tell `host` when the page is hidden or left. `visibilitychange` is the
/// last thing a phone's browser says; `pagehide` covers a tab closed or
/// another address opened where the first doesn't come.
fn listen_for_the_end(host: &Rc<RefCell<WebHost>>) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let listen = |target: &web_sys::EventTarget, event: &str, hidden: fn() -> bool| {
        let host = host.clone();
        let f = Closure::<dyn FnMut()>::new(move || {
            // An event never interrupts a frame; one that somehow did is
            // let go rather than panicking on the borrow.
            if hidden()
                && let Ok(mut h) = host.try_borrow_mut()
            {
                h.page_hidden();
            }
        });
        let _ = target.add_event_listener_with_callback(event, f.as_ref().unchecked_ref());
        // The page's whole life, like the frame callback.
        f.forget();
    };
    if let Some(d) = window.document() {
        listen(&d, "visibilitychange", || {
            web_sys::window()
                .and_then(|w| w.document())
                .is_some_and(|d| d.visibility_state() == web_sys::VisibilityState::Hidden)
        });
    }
    listen(&window, "pagehide", || true);
}

/// Run `make(screen)`'s game on the page: the backend on `config`, the
/// pack at `pack_url`, then a frame per animation frame. Errors show over
/// the canvas.
pub fn run_game<G: Game + 'static>(
    config: WebConfig,
    pack_url: String,
    make: impl FnOnce(Vec2) -> G + 'static,
) {
    install_panic_hook();
    wasm_bindgen_futures::spawn_local(async move {
        let mut host = match WebHost::new(config).await {
            Ok(h) => h,
            Err(e) => return fail(&e),
        };
        if let Err(e) = host.load_pack(&pack_url).await {
            return fail(&e);
        }
        let game = make(host.screen());
        let query = Query::from_location();
        // `?replay=<url>` / `?record` (issue #67): the game is the save's
        // name, as on the PC.
        let screen = host.screen();
        let name = host.config.save_name.clone();
        let mut session = match crate::replay::WebSession::from_query(
            &query,
            &name,
            (screen.x as u16, screen.y as u16),
        )
        .await
        {
            Ok(s) => s,
            Err(e) => return fail(&e),
        };
        session.start(&game);
        // `?frames=N`: a smoke run (`cargo xtask test web` on a project),
        // like the PC's TRINO_SMOKE_FRAMES.
        let smoke = query.get("frames").and_then(|f| f.parse::<u64>().ok());
        let mut frames = 0u64;
        let game = Rc::new(RefCell::new(game));
        if smoke.is_none() && !session.is_replay() {
            let game = game.clone();
            host.on_closing(move |host| game.borrow_mut().closing(&mut host.platform));
        }
        run(host, move |host, dt| {
            let game = &mut *game.borrow_mut();
            if let Some(screen) = host.sync_size() {
                game.resize(screen);
            }
            let live = host.poll_players();
            let Some((players, dt)) = session.input(&live, dt) else {
                // The replay ended: its verdict once, then its last frame
                // stays on the canvas (a screenshot can take it).
                if let Some(pass) = session.finish() {
                    crate::js::trino_finish(pass, (!pass).then(|| "replay diverged".to_string()));
                }
                game.render(&mut host.renderer);
                host.end_frame();
                return Flow::Continue;
            };
            if session.is_replay() {
                host.platform.frame_seconds = None;
                host.platform.players.publish_players(&players);
            }
            host.pump_groups();
            game.update_with(&mut host.platform, &players.players[0], &mut host.audio, dt);
            host.note_update();
            session.after(game, &players, dt);
            host.renderer
                .apply_access(&trino_core::Platform::access(&host.platform));
            game.render(&mut host.renderer);
            host.end_frame();
            frames += 1;
            if smoke.is_some_and(|n| frames >= n) {
                session.finish();
                crate::js::log(&host.frame_line("game"));
                crate::js::log(&host.vram_line());
                crate::js::log(&host.audio_line());
                crate::js::trino_finish(true, None);
                return Flow::Stop;
            }
            Flow::Continue
        });
    });
}

/// A fatal setup error: on the page and in the console.
pub fn fail(e: &str) {
    crate::js::log(&format!("TRINO_TEST_FAIL:{e}"));
    crate::js::trino_error_overlay(e);
    failed(e, None);
    crate::js::trino_finish(false, Some(e.to_string()));
}

/// The Web's trace host (issue #62).
mod trace {
    use trino_core::trace::{self, Hooks, TracePlatform};
    use trino_render_wgpu::trace_host::{TraceHost, clock};
    use wasm_bindgen::JsValue;

    /// Record when the build has `trino-core/trace`: lines on the console,
    /// zones as `performance.measure` entries.
    pub fn start() -> Option<TraceHost> {
        let host = TraceHost::start(
            TracePlatform::Web,
            "web",
            Box::new(|l: &str| crate::js::log(l)),
        )?
        .flush_every(120);
        trace::set_hooks(Some(Hooks {
            begin: |_, _| {},
            end: measure,
            counter: |_, _| {},
            frame: |_| {},
        }));
        Some(host)
    }

    /// `performance.measure(name, { start, end })`, the zone's times moved
    /// from the trace clock onto `performance.now()`'s.
    fn measure(_track: u8, name: &'static str, start_us: u32, end_us: u32) {
        let Some(perf) = web_sys::window().and_then(|w| w.performance()) else {
            return;
        };
        let now_ms = perf.now();
        let back = |us: u32| now_ms - clock().wrapping_sub(us) as f64 / 1000.0;
        let opts = js_sys::Object::new();
        let _ = js_sys::Reflect::set(&opts, &"start".into(), &JsValue::from(back(start_us)));
        let _ = js_sys::Reflect::set(&opts, &"end".into(), &JsValue::from(back(end_us)));
        if let Ok(f) = js_sys::Reflect::get(&perf, &"measure".into())
            && let Ok(f) = wasm_bindgen::JsCast::dyn_into::<js_sys::Function>(f)
        {
            let _ = f.call2(&perf, &JsValue::from_str(name), &opts);
        }
    }
}
