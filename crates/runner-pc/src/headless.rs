//! Headless test mode (ADR 0050): a game run with no window and no display,
//! frame by frame and deterministic, with its picture and its mixed audio
//! captured — the PC's batch mode for tests, CI and evidence.
//!
//! [`Headless`] owns the same backends a window does ([`PcRenderer`]
//! offscreen, [`PcAudio`] offline, [`PcPlatform`]) and drives the game the
//! way [`crate::run`] does, with three differences that make two runs of
//! the same input give the same bytes on one machine:
//!
//! - **Time is the run's, not the machine's.** Every update gets `dt =
//!   1 / fps`; the platform's clock is manual
//!   ([`PcPlatform::set_manual_clock`]) and moves by exactly one frame per
//!   step (`floor((i+1)·10⁶/fps) − floor(i·10⁶/fps)` µs on step `i`); the
//!   wall clock (`unix_seconds`) is pinned. A slow machine runs slower, it
//!   never plays differently.
//! - **Audio follows the frames** (the A/V sync rule): step `i` renders
//!   `floor((i+1)·rate/fps) − floor(i·rate/fps)` stereo frames of the mix,
//!   in pulls of at most 1024 frames (a streamed track refills its ring once
//!   per pull), so after `N` steps exactly `floor(N·rate/fps)` frames exist
//!   and frame `k`'s sound sits at sample `floor(k·rate/fps)`.
//! - **Nothing from the player's machine:** no save unless
//!   [`HeadlessConfig::save_dir`], default accessibility, no system language
//!   unless one is given, quality pinned to High (the native profile), asset
//!   groups ready by the next step whatever the disk's speed
//!   ([`GroupPolicy::Immediate`]), no worker threads in the audio.
//!
//! ```ignore
//! let cfg = HeadlessConfig::new("castle64", SimProfile::N64)
//!     .assets(AssetSource::bake("assets", "target/headless/pc"));
//! let mut h = Headless::new(cfg, castle64::Castle64Game::new)?;
//! h.record(Recorder::new().gif("out.gif", 3).wav("out.wav"))?;
//! let verdict = h.run_replay(&std::fs::read("run.trec")?, None)?;
//! let report = h.stop_recording()?;
//! ```
//!
//! [`crate::run`] runs here instead of opening a window when
//! `TRINO_HEADLESS=1` ([`run_from_env`]); `cargo xtask headless run` is the
//! command-line face.

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use trino_core::replay::Session;
// In this module's signatures, so a project's test needs no other crate.
pub use trino_core::{Button, HwTier, InputState, PlayersInput};
pub use trino_platform_pc::SimProfile;

use trino_core::{DeviceKind, Game, Seats, Vec2};
use trino_platform_pc::{PcAudio, PcPlatform, PcRenderer};

use crate::GroupLoader;

/// What [`HeadlessConfig::unix_time`] pins the wall clock to by default:
/// 2026-01-01 00:00:00 UTC.
pub const DEFAULT_UNIX_TIME: u64 = 1_767_225_600;

/// The most stereo frames one [`PcAudio::render`] pull asks for (a stream's
/// ring holds half a second and refills once per pull).
pub const AUDIO_CHUNK: usize = 1024;

/// Where a headless run's assets come from.
#[derive(Clone, Debug)]
pub enum AssetSource {
    /// Bake the masters under `assets` (a `manifest.toml`) into `out`, then
    /// load them.
    Bake { assets: PathBuf, out: PathBuf },
    /// An existing PC bake (a package's, or one made earlier).
    Baked(PathBuf),
    /// No assets (a game that draws without any, a unit test).
    None,
}

impl AssetSource {
    pub fn bake(assets: impl Into<PathBuf>, out: impl Into<PathBuf>) -> AssetSource {
        AssetSource::Bake {
            assets: assets.into(),
            out: out.into(),
        }
    }

    /// The bake the run loads from.
    fn baked_dir(&self) -> Option<&Path> {
        match self {
            AssetSource::Bake { out, .. } => Some(out),
            AssetSource::Baked(dir) => Some(dir),
            AssetSource::None => None,
        }
    }
}

/// When a group the game asked for ([`trino_core::Platform::load_group`])
/// is ready.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GroupPolicy {
    /// Fully loaded before the next step's update, however long the disk
    /// takes: the same frame on every machine (the default).
    #[default]
    Immediate,
    /// Like a window: a wall-clock slice per step. Timing-dependent, for
    /// reproducing a streaming problem, never for a golden.
    Budgeted(Duration),
}

/// A headless run's setup ([`Headless::new`]). Build with
/// [`HeadlessConfig::new`] and the setters.
#[derive(Clone, Debug)]
pub struct HeadlessConfig {
    /// The game's name: a replay's header must name it, a recording does.
    pub name: String,
    pub profile: SimProfile,
    pub tier: HwTier,
    /// Steps per second of game time (`dt = 1 / fps`). 60 by default.
    pub fps: u32,
    /// The mix's sample rate. 48 000 by default.
    pub audio_rate: u32,
    pub assets: AssetSource,
    pub groups: GroupPolicy,
    /// Where `<name>.sav` goes; `None` (the default): no save, the game's
    /// saves report `Unsupported`.
    pub save_dir: Option<PathBuf>,
    /// The renderer's strict mode (content past the profile's budgets
    /// panics), and on a console profile with [`AssetSource::Bake`] the
    /// console's RAM plan for every group load.
    pub strict: bool,
    /// What `Platform::unix_seconds` reads at step 0.
    pub unix_time: u64,
    /// `Platform::system_language` (a tag such as `pt-BR`); `None` by
    /// default, so the game takes its own default.
    pub language: Option<String>,
    /// The picture's size, replacing the profile's (the native profile
    /// renders 640×480 otherwise).
    pub size: Option<(u32, u32)>,
    /// Keep the whole run's audio for [`Headless::audio`] (the default);
    /// off for a long run that only records it to a file.
    pub keep_audio: bool,
}

impl HeadlessConfig {
    pub fn new(name: impl Into<String>, profile: SimProfile) -> HeadlessConfig {
        HeadlessConfig {
            name: name.into(),
            profile,
            tier: HwTier::Base,
            fps: 60,
            audio_rate: 48_000,
            assets: AssetSource::None,
            groups: GroupPolicy::Immediate,
            save_dir: None,
            strict: false,
            unix_time: DEFAULT_UNIX_TIME,
            language: None,
            size: None,
            keep_audio: true,
        }
    }

    pub fn assets(mut self, assets: AssetSource) -> Self {
        self.assets = assets;
        self
    }

    pub fn tier(mut self, tier: HwTier) -> Self {
        self.tier = tier;
        self
    }

    pub fn fps(mut self, fps: u32) -> Self {
        self.fps = fps;
        self
    }

    pub fn audio_rate(mut self, rate: u32) -> Self {
        self.audio_rate = rate;
        self
    }

    pub fn groups(mut self, groups: GroupPolicy) -> Self {
        self.groups = groups;
        self
    }

    pub fn save_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.save_dir = Some(dir.into());
        self
    }

    pub fn strict(mut self, on: bool) -> Self {
        self.strict = on;
        self
    }

    pub fn unix_time(mut self, secs: u64) -> Self {
        self.unix_time = secs;
        self
    }

    pub fn language(mut self, tag: impl Into<String>) -> Self {
        self.language = Some(tag.into());
        self
    }

    pub fn size(mut self, w: u32, h: u32) -> Self {
        self.size = Some((w, h));
        self
    }

    pub fn keep_audio(mut self, on: bool) -> Self {
        self.keep_audio = on;
        self
    }
}

/// Why a headless run couldn't start.
#[derive(Debug)]
pub enum HeadlessError {
    /// No GPU adapter (a machine without one, a sandbox): tests skip on it
    /// unless `TRINO_REQUIRE_GPU` is set.
    NoGpu(String),
    /// The config makes no sense (fps or rate 0).
    Config(String),
    /// The bake or the upload failed.
    Assets(String),
}

impl std::fmt::Display for HeadlessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HeadlessError::NoGpu(e) => write!(f, "no GPU adapter: {e}"),
            HeadlessError::Config(e) => write!(f, "headless config: {e}"),
            HeadlessError::Assets(e) => write!(f, "assets: {e}"),
        }
    }
}

impl std::error::Error for HeadlessError {}

/// One step's result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StepOut {
    /// The step's index (0 for the first).
    pub frame: u64,
    /// Stereo frames of audio this step rendered.
    pub audio_frames: usize,
}

/// A frame read back from the GPU (RGBA8, rows top to bottom).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

impl Frame {
    /// [`frame_hash`] of its pixels.
    pub fn hash(&self) -> u64 {
        frame_hash(&self.rgba)
    }

    /// The frame as a PNG.
    pub fn write_png(&self, path: &Path) -> Result<(), String> {
        crate::write_png(path, self.w, self.h, &self.rgba)
    }
}

/// A finished replay ([`Headless::run_replay`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayVerdict {
    /// Frames played.
    pub frames: u32,
    /// Hashes compared.
    pub checked: u32,
    /// The game's last state hash.
    pub hash: u64,
}

/// FNV-1a 64 of `bytes` (a frame's pixels: two runs that drew the same
/// picture have the same hash).
pub fn frame_hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Stereo frames of audio that exist after `steps` steps (the A/V sync
/// rule: `floor(steps·rate/fps)`).
pub fn audio_frames_after(steps: u64, rate: u32, fps: u32) -> u64 {
    (steps as u128 * rate as u128 / fps.max(1) as u128) as u64
}

/// Microseconds of game time after `steps` steps (`floor(steps·10⁶/fps)`).
pub fn micros_after(steps: u64, fps: u32) -> u64 {
    (steps as u128 * 1_000_000 / fps.max(1) as u128) as u64
}

/// A [`Game`] behind a box, for a run that picks its game at run time
/// (`cargo xtask headless run --game …`): `Headless<DynGame>`.
pub struct DynGame(pub Box<dyn Game>);

impl Game for DynGame {
    fn update(
        &mut self,
        input: &trino_core::InputState,
        audio: &mut dyn trino_core::Audio,
        dt: f32,
    ) {
        self.0.update(input, audio, dt)
    }
    fn update_with(
        &mut self,
        platform: &mut dyn trino_core::Platform,
        input: &trino_core::InputState,
        audio: &mut dyn trino_core::Audio,
        dt: f32,
    ) {
        self.0.update_with(platform, input, audio, dt)
    }
    fn render(&mut self, renderer: &mut dyn trino_core::Renderer) {
        self.0.render(renderer)
    }
    fn closing(&mut self, platform: &mut dyn trino_core::Platform) {
        self.0.closing(platform)
    }
    fn state_hash(&self) -> Option<u64> {
        self.0.state_hash()
    }
    fn state_size(&self) -> usize {
        self.0.state_size()
    }
    fn save_state(&self, out: &mut [u8]) -> Option<usize> {
        self.0.save_state(out)
    }
    fn load_state(&mut self, bytes: &[u8]) -> bool {
        self.0.load_state(bytes)
    }
    fn portable_state(&self) -> bool {
        self.0.portable_state()
    }
    fn migrate_save(&mut self, from: u16, data: &mut [u8], len: usize) -> Option<usize> {
        self.0.migrate_save(from, data, len)
    }
    fn resize(&mut self, screen: Vec2) {
        self.0.resize(screen)
    }
}

/// A game running headless (see the module docs).
pub struct Headless<G: Game> {
    cfg: HeadlessConfig,
    renderer: PcRenderer,
    audio: PcAudio,
    platform: PcPlatform,
    groups: Option<GroupLoader>,
    game: Box<G>,
    /// Steps taken.
    steps: u64,
    /// The run's audio so far (interleaved stereo), when kept.
    mix: Vec<f32>,
    /// The last step's audio.
    last_mix: Vec<f32>,
    /// Stereo frames rendered so far.
    mixed: u64,
    recorder: Option<Recording>,
    /// The seats a window host keeps (`run`'s `PcInput`): the game's seat
    /// requests land here, and player 1's input comes from a keyboard on
    /// seat 0, as in a windowed smoke run.
    seats: Seats,
    /// The game asked to quit ([`quit_requested`](Self::quit_requested)).
    quit: bool,
}

impl<G: Game> Headless<G> {
    /// Set the backends up, load the assets and make the game at the
    /// picture's size.
    pub fn new(cfg: HeadlessConfig, make: impl FnOnce(Vec2) -> G) -> Result<Self, HeadlessError> {
        Self::with_baked(cfg, || (), make)
    }

    /// [`new`](Self::new) with `baked` run between the bake and the load:
    /// where a watcher starts, so nothing saved in between is missed.
    fn with_baked(
        cfg: HeadlessConfig,
        baked: impl FnOnce(),
        make: impl FnOnce(Vec2) -> G,
    ) -> Result<Self, HeadlessError> {
        if cfg.fps == 0 || cfg.audio_rate == 0 {
            return Err(HeadlessError::Config(format!(
                "fps {} and audio rate {} must be above 0",
                cfg.fps, cfg.audio_rate
            )));
        }
        let mut renderer = pollster::block_on(PcRenderer::new_headless(cfg.profile))
            .map_err(|e| HeadlessError::NoGpu(e.to_string()))?;
        renderer.set_strict(cfg.strict);
        renderer.set_hw_tier(cfg.tier);
        if let Some((w, h)) = cfg.size {
            renderer.set_internal_size(w, h);
        }
        let mut audio = PcAudio::new_offline(cfg.audio_rate);
        let mut platform = PcPlatform::new(&cfg.profile.caps().with_tier(cfg.tier));
        if let Some(dir) = &cfg.save_dir {
            platform = platform.with_save_file(dir.join(format!("{}.sav", cfg.name)));
        }
        platform.set_manual_clock(0);
        platform.pin_clock(cfg.unix_time);
        platform.set_strict_groups(cfg.strict);
        // Nobody's browser opens from a test run: addresses are accepted
        // and logged (`PcPlatform::opened_urls`), nothing more.
        platform.set_url_opener(Some(Box::new(trino_platform_pc::url::NullOpener)));
        platform.set_system_language(cfg.language.as_deref().and_then(trino_core::LangTag::parse));
        platform.set_second_screen(
            trino_core::Renderer::second_screen(&renderer).map(|s| (s.x as u16, s.y as u16)),
        );
        if let AssetSource::Bake { assets, out } = &cfg.assets {
            trino_asset_pipeline::bake_for_run(assets, trino_asset_pipeline::Platform::Pc, out)
                .map_err(|e| HeadlessError::Assets(format!("bake {}: {e}", assets.display())))?;
        }
        baked();
        let groups = match cfg.assets.baked_dir() {
            Some(dir) => {
                crate::upload_assets(dir, &mut renderer, &mut audio, &mut platform, None)
                    .map_err(HeadlessError::Assets)?;
                let mut g = GroupLoader::new(dir, &renderer, &mut platform);
                g.set_budget(match cfg.groups {
                    GroupPolicy::Immediate => Duration::MAX,
                    GroupPolicy::Budgeted(d) => d,
                });
                if let Some(plan) = strict_plan(&cfg) {
                    g = g.with_plan(plan);
                    g.check_boot();
                }
                Some(g)
            }
            None => None,
        };
        // The native profile: High, fixed (no calibration, no dynamic
        // resolution, nothing saved).
        if cfg.profile.is_native() {
            let baked = trino_core::Platform::blob(
                &platform,
                trino_core::BlobId::from_path(trino_asset_pipeline::quality::LOGICAL),
            );
            let (table, _) = trino_platform_pc::quality::baked(baked);
            let mut q = table.get(trino_core::QualityPreset::High);
            q.dynamic_resolution = None;
            renderer.apply_quality(&q);
            platform.set_quality_presets(table);
            platform.set_quality_info(Some(trino_core::QualityInfo {
                settings: q,
                scale: renderer.render_scale(),
                detected: None,
                source: trino_core::QualitySource::Forced,
                gpu: renderer.gpu_class(),
                handheld: false,
                gpu_us: 0,
            }));
        }
        // `trino.toml [players] max` (the baked `net/config`), as `run` seats
        // its devices.
        let mut seats = Seats::new();
        let net_blob = trino_core::Platform::blob(
            &platform,
            trino_core::BlobId::from_path(trino_asset_pipeline::net::LOGICAL),
        );
        let max_players = crate::max_players_from(net_blob).unwrap_or(1);
        if max_players > 1 {
            seats.set_setup(trino_core::PlayerSetup::up_to(max_players));
        }
        // No pad can rumble here, whatever the build's features (a window
        // build with the pad layer says `Disconnected` until a pad shows up).
        for p in 0..trino_core::MAX_PLAYERS as u8 {
            platform.set_rumble_support(p, trino_core::RumbleSupport::Unsupported);
        }
        let (w, h) = renderer.internal_size();
        let game = Box::new(make(Vec2::new(w as f32, h as f32)));
        Ok(Headless {
            cfg,
            renderer,
            audio,
            platform,
            groups,
            game,
            steps: 0,
            mix: Vec::new(),
            last_mix: Vec::new(),
            mixed: 0,
            recorder: None,
            seats,
            quit: false,
        })
    }

    pub fn config(&self) -> &HeadlessConfig {
        &self.cfg
    }

    /// Steps taken so far.
    pub fn steps(&self) -> u64 {
        self.steps
    }

    /// The game called `Platform::request_quit` (issue #200): a window
    /// would close here. The run keeps stepping if the caller does; the
    /// env-driven run ([`run_from_env`]) stops at once.
    pub fn quit_requested(&self) -> bool {
        self.quit
    }

    /// Tell the game it is ending ([`Game::closing`], issue #221), as a
    /// window does when it closes, with no time limit; nothing before the
    /// first step ([`crate::closing::due`]). The run is the caller's: it may
    /// go on, as a browser's page does.
    pub fn close(&mut self) {
        if crate::closing::due(self.steps, false, false) {
            self.game.closing(&mut self.platform);
        }
    }

    /// The addresses the game opened through `Platform::open_url`, oldest
    /// first. Nothing was opened: a headless run only records them.
    pub fn opened_urls(&self) -> &[String] {
        self.platform.opened_urls()
    }

    /// One frame: `players`' input, `dt = 1 / fps`.
    pub fn step(&mut self, players: &PlayersInput) -> StepOut {
        self.step_with(players, 1.0 / self.cfg.fps as f32)
    }

    /// One frame with the game's update given `dt` (a recording's own);
    /// the clock and the audio still advance by one step of `1 / fps`.
    pub fn step_with(&mut self, players: &PlayersInput, dt: f32) -> StepOut {
        let out = self.advance(players, dt, true);
        self.capture();
        out
    }

    /// [`step`](Self::step) without drawing (a sim-only stretch; the
    /// recorder gets no picture for it, the audio still plays).
    pub fn step_no_render(&mut self, players: &PlayersInput) -> StepOut {
        self.step_no_render_with(players, 1.0 / self.cfg.fps as f32)
    }

    /// [`step_with`](Self::step_with) without drawing.
    pub fn step_no_render_with(&mut self, players: &PlayersInput, dt: f32) -> StepOut {
        let out = self.advance(players, dt, false);
        if let Some(r) = &mut self.recorder {
            r.audio(&self.last_mix);
        }
        out
    }

    fn advance(&mut self, players: &PlayersInput, dt: f32, render: bool) -> StepOut {
        // The game's seat requests, then a keyboard on seat 0 holding player
        // 1's input: the devices and setup a window host publishes. Players
        // the keyboard alone doesn't give (a recording's other seats) are
        // published as given, as a window host does for a replay.
        while let Some(r) = self.platform.players.take_request() {
            self.seats.apply(r);
        }
        self.seats.begin();
        if players.connected & 1 != 0 {
            self.seats
                .report(DeviceKind::Keyboard, 0, None, players.players[0]);
        }
        let folded = *self.seats.finish();
        self.platform.players.publish(&self.seats);
        if folded != *players {
            self.platform.players.publish_players(players);
        }
        let input = players.players[0];
        crate::frame::game_frame(
            self.groups.as_mut(),
            &mut self.renderer,
            &mut self.audio,
            &mut self.platform,
            self.game.as_mut(),
            |game, platform, audio| game.update_with(platform, &input, audio, dt),
            render,
        );
        // What a window would apply: nothing here keeps it.
        while self.platform.take_input_request().is_some() {}
        while self.platform.take_rumble().is_some() {}
        let _ = self.platform.take_display_request();
        self.quit |= self.platform.take_quit_request();
        let _ = self.platform.take_access_change();
        let _ = self.platform.take_services_change();
        let _ = self.platform.take_crash_consent();
        let frame = self.steps;
        let n = (audio_frames_after(frame + 1, self.cfg.audio_rate, self.cfg.fps)
            - audio_frames_after(frame, self.cfg.audio_rate, self.cfg.fps))
            as usize;
        self.render_audio(n);
        self.platform.advance_clock(
            micros_after(frame + 1, self.cfg.fps) - micros_after(frame, self.cfg.fps),
        );
        self.steps += 1;
        StepOut {
            frame,
            audio_frames: n,
        }
    }

    fn render_audio(&mut self, frames: usize) {
        self.last_mix.clear();
        self.last_mix.resize(frames * 2, 0.0);
        for chunk in self.last_mix.chunks_mut(AUDIO_CHUNK * 2) {
            self.audio.render(chunk);
        }
        self.mixed += frames as u64;
        if self.cfg.keep_audio {
            self.mix.extend_from_slice(&self.last_mix);
        }
    }

    /// The recorder's share of the step just taken.
    fn capture(&mut self) {
        let Some(r) = &mut self.recorder else {
            return;
        };
        let frame = self.steps - 1;
        if r.wants_frame(frame) {
            let (w, h) = self.renderer.internal_size();
            let rgba = self.renderer.read_offscreen();
            r.frame(frame, w, h, rgba);
        }
        r.audio(&self.last_mix);
    }

    /// Play `bytes` (a `TREC` recording of this game) from its start, each
    /// recorded frame one step with its recorded `dt`, until it ends or
    /// `until` frames. `Err` when it can't be played, or with the first
    /// divergence (`diverged at frame N (expected …, got …)`).
    pub fn run_replay(
        &mut self,
        bytes: &[u8],
        until: Option<u32>,
    ) -> Result<ReplayVerdict, String> {
        let mut session =
            Session::replay(bytes, &self.cfg.name, until).map_err(|e| e.message().to_string())?;
        if !session.restore(self.game.as_mut()) {
            return Err(format!(
                "the recording's snapshot doesn't load into this build of `{}`",
                self.cfg.name
            ));
        }
        session.start(self.game.as_ref());
        while let Some((players, dt)) = session.input(&PlayersInput::NONE, 0.0) {
            self.step_with(&players, dt);
            session.after(self.game.as_ref(), &players, dt, &mut |_: &[u8]| {});
        }
        let r = session
            .replay_state()
            .ok_or("not a replay session (internal)")?;
        if let Some(e) = r.refused {
            return Err(e.message().to_string());
        }
        if let Some(d) = r.diverged {
            return Err(format!(
                "diverged at frame {} (expected {:#018x}, got {:#018x})",
                d.frame, d.expected, d.got
            ));
        }
        Ok(ReplayVerdict {
            frames: r.position(),
            checked: r.checked,
            hash: r.last_hash.unwrap_or(0),
        })
    }

    /// The renderer's counters for the last drawn frame.
    pub fn stats(&self) -> trino_core::FrameStats {
        trino_core::Renderer::stats(&self.renderer)
    }

    /// The last drawn frame (the main screen).
    pub fn frame(&self) -> Frame {
        let (w, h) = self.renderer.internal_size();
        Frame {
            w,
            h,
            rgba: self.renderer.read_offscreen(),
        }
    }

    /// The last drawn frame of the second screen (the 3DS profile's touch
    /// screen), `None` on one screen.
    pub fn second_screen(&self) -> Option<Frame> {
        let s = trino_core::Renderer::second_screen(&self.renderer)?;
        Some(Frame {
            w: s.x as u32,
            h: s.y as u32,
            rgba: self.renderer.read_second_screen(),
        })
    }

    /// The run's audio so far: interleaved stereo at
    /// [`HeadlessConfig::audio_rate`] (empty with `keep_audio` off).
    pub fn audio(&self) -> &[f32] {
        &self.mix
    }

    /// The last step's audio (interleaved stereo).
    pub fn last_audio(&self) -> &[f32] {
        &self.last_mix
    }

    /// Stereo frames rendered so far (kept or not).
    pub fn audio_frames(&self) -> u64 {
        self.mixed
    }

    /// The game's [`Game::state_hash`].
    pub fn state_hash(&self) -> Option<u64> {
        self.game.state_hash()
    }

    pub fn game(&self) -> &G {
        &self.game
    }

    pub fn game_mut(&mut self) -> &mut G {
        &mut self.game
    }

    /// The backends and the game, for what this API doesn't cover.
    pub fn parts(&mut self) -> (&mut PcRenderer, &mut PcAudio, &mut PcPlatform, &mut G) {
        (
            &mut self.renderer,
            &mut self.audio,
            &mut self.platform,
            &mut self.game,
        )
    }

    /// Record every step from now on to `recorder`'s files (a recording
    /// already running is finished first).
    pub fn record(&mut self, recorder: Recorder) -> Result<(), String> {
        if self.recorder.is_some() {
            self.stop_recording()?;
        }
        self.recorder = Some(recorder.start(self.cfg.fps, self.cfg.audio_rate)?);
        Ok(())
    }

    /// Finish the recording: every file written and closed.
    pub fn stop_recording(&mut self) -> Result<RecordReport, String> {
        match self.recorder.take() {
            Some(r) => r.finish(),
            None => Ok(RecordReport::default()),
        }
    }
}

impl<G: Game> Drop for Headless<G> {
    fn drop(&mut self) {
        if let Some(r) = self.recorder.take() {
            let _ = r.finish();
        }
    }
}

/// The console's RAM plan when strict mode and the masters ask for it.
fn strict_plan(cfg: &HeadlessConfig) -> Option<trino_asset_pipeline::memory::MemoryPlan> {
    let AssetSource::Bake { assets, .. } = &cfg.assets else {
        return None;
    };
    let platform = match cfg.profile {
        SimProfile::N64 => trino_asset_pipeline::Platform::N64,
        SimProfile::N3ds => trino_asset_pipeline::Platform::N3ds,
        _ => return None,
    };
    if !cfg.strict {
        return None;
    }
    Some(
        trino_asset_pipeline::memory::plan(assets, platform, cfg.tier)
            .unwrap_or_else(|e| panic!("strict mode: memory plan: {e}")),
    )
}

/// What a headless run writes as it goes: PNG frames, a GIF, a WAV. Each
/// streams to disk (frames on writer threads with bounded queues, the WAV
/// through a buffer), so a long run holds a few frames, not the run.
#[derive(Clone, Debug, Default)]
pub struct Recorder {
    png: Option<(PathBuf, u64, u64)>,
    gif: Option<(PathBuf, u64)>,
    wav: Option<PathBuf>,
}

impl Recorder {
    pub fn new() -> Recorder {
        Recorder::default()
    }

    /// Every frame as `<dir>/frame_000000.png` (numbered from 0 in capture
    /// order, the `TRINO_CAPTURE` layout `ffmpeg -i frame_%06d.png` reads).
    pub fn png_dir(self, dir: impl Into<PathBuf>) -> Recorder {
        self.png_frames(dir, 0, 1)
    }

    /// From step `from`, one step in `every`.
    pub fn png_frames(mut self, dir: impl Into<PathBuf>, from: u64, every: u64) -> Recorder {
        self.png = Some((dir.into(), from, every.max(1)));
        self
    }

    /// An animated GIF of one step in `every` (3 at 60 fps: 20 fps, the
    /// GIF's delays are centiseconds), looping.
    pub fn gif(mut self, path: impl Into<PathBuf>, every: u64) -> Recorder {
        self.gif = Some((path.into(), every.max(1)));
        self
    }

    /// The mix as a 16-bit stereo WAV.
    pub fn wav(mut self, path: impl Into<PathBuf>) -> Recorder {
        self.wav = Some(path.into());
        self
    }

    fn start(self, fps: u32, rate: u32) -> Result<Recording, String> {
        // Writer threads must not depend on the cwd (a host may move it).
        let abs = |p: &Path| std::path::absolute(p).map_err(|e| format!("{}: {e}", p.display()));
        let png = match &self.png {
            Some((dir, from, every)) => {
                let dir = abs(dir)?;
                std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                Some((
                    crate::CaptureConfig {
                        dir,
                        from: *from,
                        every: *every,
                    },
                    crate::FrameWriter::new(),
                ))
            }
            None => None,
        };
        let gif = match &self.gif {
            Some((path, every)) => Some(GifWriter::start(abs(path)?, *every, fps)?),
            None => None,
        };
        let wav = match &self.wav {
            Some(path) => Some(WavWriter::create(&abs(path)?, rate)?),
            None => None,
        };
        Ok(Recording { png, gif, wav })
    }
}

/// What a recording wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RecordReport {
    pub png_dir: Option<PathBuf>,
    pub png_frames: u64,
    pub gif: Option<PathBuf>,
    pub gif_frames: u64,
    pub wav: Option<PathBuf>,
    /// Stereo frames in the WAV.
    pub wav_frames: u64,
}

/// A recording in progress.
struct Recording {
    png: Option<(crate::CaptureConfig, crate::FrameWriter)>,
    gif: Option<GifWriter>,
    wav: Option<WavWriter>,
}

impl Recording {
    fn wants_frame(&self, frame: u64) -> bool {
        self.png
            .as_ref()
            .is_some_and(|(c, _)| c.index_of(frame).is_some())
            || self.gif.as_ref().is_some_and(|g| g.wants(frame))
    }

    fn frame(&mut self, frame: u64, w: u32, h: u32, rgba: Vec<u8>) {
        if let Some(g) = &mut self.gif
            && g.wants(frame)
        {
            g.push(w, h, rgba.clone());
        }
        if let Some((c, writer)) = &mut self.png
            && let Some(i) = c.index_of(frame)
        {
            writer.push(c.path(i), w, h, rgba);
        }
    }

    fn audio(&mut self, stereo: &[f32]) {
        if let Some(w) = &mut self.wav {
            w.write(stereo);
        }
    }

    /// Every output finished and closed (one failing doesn't leave the
    /// others half written), then the first error, if any.
    fn finish(mut self) -> Result<RecordReport, String> {
        let mut report = RecordReport::default();
        let mut first: Option<String> = None;
        if let Some((c, mut writer)) = self.png.take() {
            let (n, check) = writer.finish_checked();
            report.png_frames = n;
            if let Err(e) = check {
                first.get_or_insert(format!("{}: {e}", c.dir.display()));
            }
            report.png_dir = Some(c.dir);
        }
        if let Some(g) = self.gif.take() {
            match g.finish() {
                Ok((path, n)) => {
                    report.gif = Some(path);
                    report.gif_frames = n;
                }
                Err(e) => {
                    first.get_or_insert(e);
                }
            }
        }
        if let Some(w) = self.wav.take() {
            let (path, n, check) = w.finish();
            report.wav = Some(path);
            report.wav_frames = n;
            if let Err(e) = check {
                first.get_or_insert(e);
            }
        }
        match first {
            None => Ok(report),
            Some(e) => Err(e),
        }
    }
}

/// One GIF frame on its way to the encoder: width, height, RGBA8, delay
/// in centiseconds.
type GifFrame = (u32, u32, Vec<u8>, u16);

/// An animated GIF encoded on its own thread (quantizing a frame takes
/// longer than drawing it).
struct GifWriter {
    path: PathBuf,
    every: u64,
    fps: u32,
    /// GIF frames sent so far.
    sent: u64,
    tx: Option<SyncSender<GifFrame>>,
    worker: Option<JoinHandle<Result<u64, String>>>,
}

impl GifWriter {
    fn start(path: PathBuf, every: u64, fps: u32) -> Result<GifWriter, String> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let file = File::create(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let (tx, rx) = sync_channel::<GifFrame>(4);
        let shown = path.display().to_string();
        let worker = std::thread::spawn(move || {
            let mut encoder: Option<gif::Encoder<BufWriter<File>>> = None;
            let mut file = Some(BufWriter::new(file));
            let mut n = 0u64;
            for (w, h, mut rgba, delay) in rx {
                if encoder.is_none() {
                    let f = file.take().expect("one encoder");
                    let mut e = gif::Encoder::new(f, w as u16, h as u16, &[])
                        .map_err(|e| format!("{shown}: {e}"))?;
                    e.set_repeat(gif::Repeat::Infinite)
                        .map_err(|e| format!("{shown}: {e}"))?;
                    encoder = Some(e);
                }
                let mut frame = gif::Frame::from_rgba_speed(w as u16, h as u16, &mut rgba, 10);
                frame.delay = delay;
                encoder
                    .as_mut()
                    .expect("made above")
                    .write_frame(&frame)
                    .map_err(|e| format!("{shown}: {e}"))?;
                n += 1;
            }
            Ok(n)
        });
        Ok(GifWriter {
            path,
            every,
            fps,
            sent: 0,
            tx: Some(tx),
            worker: Some(worker),
        })
    }

    fn wants(&self, frame: u64) -> bool {
        frame.is_multiple_of(self.every)
    }

    fn push(&mut self, w: u32, h: u32, rgba: Vec<u8>) {
        // Each frame's delay in centiseconds, rounded so the total keeps
        // to the run's time (3.33 cs at 60 fps / 2 alternates 3 and 4).
        let cs = |k: u64| {
            (k as u128 * self.every as u128 * 100 + self.fps as u128 / 2) / self.fps as u128
        };
        let delay = (cs(self.sent + 1) - cs(self.sent)).max(1) as u16;
        self.sent += 1;
        if let Some(tx) = &self.tx {
            let _ = tx.send((w, h, rgba, delay));
        }
    }

    /// The GIF closed, and its frame count. A run that captured no frame
    /// leaves no file (an empty one isn't a GIF) and is an error.
    fn finish(mut self) -> Result<(PathBuf, u64), String> {
        self.tx = None;
        let n = match self.worker.take().map(JoinHandle::join) {
            Some(Ok(r)) => r?,
            Some(Err(_)) => {
                return Err(format!("{}: the GIF writer panicked", self.path.display()));
            }
            None => 0,
        };
        if n == 0 {
            let _ = std::fs::remove_file(&self.path);
            return Err(format!(
                "{}: no frame was captured, so no GIF was written",
                self.path.display()
            ));
        }
        Ok((self.path.clone(), n))
    }
}

/// A 16-bit stereo PCM WAV written as the run goes; the sizes in its
/// header are filled at the end.
struct WavWriter {
    path: PathBuf,
    rate: u32,
    out: BufWriter<File>,
    /// Stereo frames written (whole, the header's count).
    frames: u64,
    /// The most data bytes the header can name.
    max_data: u64,
    error: Option<String>,
}

/// The most PCM bytes a WAV's 32-bit sizes can name (`RIFF` counts 36 more).
const WAV_MAX_DATA: u64 = u32::MAX as u64 - 36;

impl WavWriter {
    fn create(path: &Path, rate: u32) -> Result<WavWriter, String> {
        Self::create_with_limit(path, rate, WAV_MAX_DATA)
    }

    /// [`create`](Self::create) with a smaller size limit (tests).
    fn create_with_limit(path: &Path, rate: u32, max_data: u64) -> Result<WavWriter, String> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        let f = File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut out = BufWriter::new(f);
        out.write_all(&wav_header(rate, 0))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(WavWriter {
            path: path.to_path_buf(),
            rate,
            out,
            frames: 0,
            max_data,
            error: None,
        })
    }

    /// Append `stereo`. Past the WAV's 4 GB limit (or after a write error)
    /// nothing more is written and [`finish`](Self::finish) reports it; the
    /// file stays a valid WAV of what came before.
    fn write(&mut self, stereo: &[f32]) {
        if self.error.is_some() {
            return;
        }
        let frames = (stereo.len() / 2) as u64;
        if (self.frames + frames) * 4 > self.max_data {
            self.error = Some(format!(
                "the audio passed the WAV format's {} bytes after {} frames",
                self.max_data, self.frames
            ));
            return;
        }
        let mut bytes = Vec::with_capacity(stereo.len() * 2);
        for s in &stereo[..frames as usize * 2] {
            bytes.extend_from_slice(&pcm16(*s).to_le_bytes());
        }
        match self.out.write_all(&bytes) {
            Ok(()) => self.frames += frames,
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    /// The header's sizes filled for the frames written, the file closed:
    /// its path, frames, and the first error of the run.
    fn finish(self) -> (PathBuf, u64, Result<(), String>) {
        let shown = self.path.display().to_string();
        // `write` keeps the data within `max_data` (≤ u32::MAX - 36).
        let data = (self.frames * 4).min(WAV_MAX_DATA) as u32;
        let rate = self.rate;
        let sizes = match self.out.into_inner() {
            Ok(mut f) => f
                .seek(SeekFrom::Start(0))
                .and_then(|_| f.write_all(&wav_header(rate, data)))
                .and_then(|_| f.flush())
                .map_err(|e| format!("{shown}: {e}")),
            Err(e) => Err(format!("{shown}: {e}")),
        };
        let check = match self.error {
            Some(e) => Err(format!("{shown}: {e}")),
            None => sizes,
        };
        (self.path, self.frames, check)
    }
}

/// `-1..=1` to a 16-bit sample (clamped, rounded).
fn pcm16(s: f32) -> i16 {
    (s.clamp(-1.0, 1.0) * 32767.0).round() as i16
}

/// The 44-byte header of a 16-bit stereo PCM WAV with `data` bytes (the
/// `RIFF` size saturates past `u32::MAX - 36`: no WAV holds that much).
pub fn wav_header(rate: u32, data: u32) -> [u8; 44] {
    let mut h = [0u8; 44];
    h[0..4].copy_from_slice(b"RIFF");
    h[4..8].copy_from_slice(&data.saturating_add(36).to_le_bytes());
    h[8..12].copy_from_slice(b"WAVE");
    h[12..16].copy_from_slice(b"fmt ");
    h[16..20].copy_from_slice(&16u32.to_le_bytes());
    h[20..22].copy_from_slice(&1u16.to_le_bytes()); // PCM
    h[22..24].copy_from_slice(&2u16.to_le_bytes()); // stereo
    h[24..28].copy_from_slice(&rate.to_le_bytes());
    h[28..32].copy_from_slice(&(rate * 4).to_le_bytes());
    h[32..34].copy_from_slice(&4u16.to_le_bytes());
    h[34..36].copy_from_slice(&16u16.to_le_bytes());
    h[36..40].copy_from_slice(b"data");
    h[40..44].copy_from_slice(&data.to_le_bytes());
    h
}

/// Root mean square of interleaved samples (0 for none).
pub fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|s| (*s as f64) * (*s as f64)).sum();
    (sum / samples.len() as f64).sqrt() as f32
}

/// A video of a [`Recorder::png_dir`] and its WAV through `ffmpeg` (H.264 +
/// AAC, even dimensions, nearest-neighbour ×`scale`). `Ok(false)` when no
/// `ffmpeg` is on the `PATH` (nothing written); never needed by a test.
pub fn mux_ffmpeg(
    png_dir: &Path,
    wav: Option<&Path>,
    fps: u32,
    scale: u32,
    out: &Path,
) -> Result<bool, String> {
    match std::process::Command::new("ffmpeg")
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
    {
        Ok(s) if s.success() => {}
        _ => return Ok(false),
    }
    let mut cmd = std::process::Command::new("ffmpeg");
    cmd.args(["-y", "-loglevel", "error", "-framerate"])
        .arg(fps.to_string())
        .arg("-i")
        .arg(png_dir.join("frame_%06d.png"));
    if let Some(w) = wav {
        cmd.arg("-i").arg(w);
    }
    let k = scale.max(1);
    cmd.arg("-vf")
        .arg(format!(
            "scale=trunc(iw*{k}/2)*2:trunc(ih*{k}/2)*2:flags=neighbor"
        ))
        .args(["-c:v", "libx264", "-pix_fmt", "yuv420p"]);
    if wav.is_some() {
        cmd.args(["-c:a", "aac", "-shortest"]);
    }
    cmd.arg(out);
    // ffmpeg's own messages go to stderr; stdout stays the caller's.
    let status = cmd
        .stdout(std::process::Stdio::null())
        .status()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if !status.success() {
        return Err(format!("ffmpeg exited with {status}"));
    }
    Ok(true)
}

/// `TRINO_HEADLESS=1` (or `true`): [`crate::run`] and `apps/pc` run
/// headless instead of opening a window.
pub fn requested() -> bool {
    matches!(
        std::env::var("TRINO_HEADLESS").as_deref(),
        Ok("1" | "true" | "on")
    )
}

/// What a host's headless run needs to know about its game.
#[derive(Clone, Debug)]
pub struct EnvRun {
    /// The game's name (recordings, `TRINO_FRAME`-style lines).
    pub name: String,
    pub assets: AssetSource,
    /// The profile when `TRINO_SIM` says none.
    pub default_profile: SimProfile,
}

/// The frames a headless run plays without `TRINO_SMOKE_FRAMES` or a
/// replay.
pub const DEFAULT_FRAMES: u64 = 60;

/// Run the game headless as the environment says (what `TRINO_HEADLESS=1`
/// does): `TRINO_SIM`, `TRINO_SMOKE_FRAMES` (default: a replay's end, else
/// [`DEFAULT_FRAMES`]), `TRINO_FIXED_DT` (fps = 1 / dt, default 60),
/// `TRINO_REPLAY`/`TRINO_REPLAY_UNTIL`/`TRINO_RECORD*`, `TRINO_CAPTURE*`
/// (PNG frames), `TRINO_CAPTURE_VIDEO=<x.gif|dir|x.mp4>` (an mp4 through
/// `ffmpeg` when it is on the `PATH`: [`mux_ffmpeg`]),
/// `TRINO_CAPTURE_AUDIO=<x.wav>`, `TRINO_SCREENSHOT` (the last frame),
/// `TRINO_STRICT`, `TRINO_LANG`, `TRINO_ACCESS`. The game gets its last call
/// ([`Game::closing`]) at the end, except after a replay. Prints the
/// `TRINO_TEXTURES:`, `TRINO_AUDIO:` and `TRINO_HEADLESS:` lines and
/// `TRINO_RUN_OK frames=N`; `Err` on a setup error or a replay that
/// diverged. With any of the `TRINO_PLAY_*` variables the game has the
/// editor's link too ([`crate::play`]), and with `TRINO_PLAY_CONTROL` its
/// frames last what they would in a window.
pub fn run_from_env<G: Game>(env: EnvRun, make: impl FnOnce(Vec2) -> G) -> Result<(), String> {
    run_watching(env, &[], make)
}

/// [`run_from_env`] that also watches the project's folders in `also`
/// ([`crate::RunConfig::watch`]).
pub(crate) fn run_watching<G: Game>(
    env: EnvRun,
    also: &[PathBuf],
    make: impl FnOnce(Vec2) -> G,
) -> Result<(), String> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.is_empty());
    let profile = var("TRINO_SIM")
        .and_then(|v| SimProfile::parse(&v))
        .unwrap_or(env.default_profile);
    // `TRINO_FIXED_DT` is the update's dt as given; the clock and the mix
    // step at the nearest whole fps (0.018 s: dt 0.018, 56 steps a second).
    let given_dt = crate::fixed_dt_from(|k| std::env::var(k).ok());
    let fps = run_fps(given_dt);
    let mut cfg = HeadlessConfig::new(&env.name, profile)
        .assets(env.assets)
        .tier(crate::tier_from_env())
        .fps(fps)
        .strict(matches!(var("TRINO_STRICT").as_deref(), Some("1" | "true")))
        .keep_audio(false);
    if let Some(l) = var("TRINO_LANG") {
        cfg = cfg.language(l);
    }
    let t0 = Instant::now();
    let mut play = None;
    let link = match cfg.assets.clone() {
        AssetSource::Bake { assets, out } if crate::play::asked() => Some((assets, out)),
        _ => None,
    };
    let baked = || {
        if let Some((assets, out)) = &link {
            let root = assets.parent().unwrap_or(Path::new(""));
            play = Some(crate::play::PlayHost::start(root, out, also));
        }
    };
    let mut h = Headless::with_baked(cfg, baked, make).map_err(|e| e.to_string())?;
    if let Some(a) = var("TRINO_ACCESS") {
        let s = trino_core::AccessSettings::parse_text(trino_core::AccessSettings::DEFAULT, &a);
        h.platform.load_access(s);
    }
    let (w, h_px) = h.renderer.internal_size();
    let mut session =
        trino_platform_pc::replay_host::InputSession::from_env(&env.name, (w as u16, h_px as u16))?;
    session.restore(h.game.as_mut());
    session.start(h.game.as_ref());
    if let Some(p) = &play {
        p.offer(&mut h.platform);
    }
    // The recorder: TRINO_CAPTURE (PNGs), TRINO_CAPTURE_VIDEO, _AUDIO.
    let mut rec = Recorder::new();
    let mut recording = false;
    if let Some(c) = crate::CaptureConfig::from_vars(|k| std::env::var(k).ok()) {
        rec = rec.png_frames(c.dir, c.from, c.every);
        recording = true;
    }
    // An mp4 is the PNG frames and the WAV muxed by ffmpeg at the end.
    let mut mp4: Option<(PathBuf, PathBuf, PathBuf)> = None;
    if let Some(v) = var("TRINO_CAPTURE_VIDEO") {
        let every = var("TRINO_CAPTURE_EVERY")
            .and_then(|e| e.parse().ok())
            .unwrap_or_else(|| (fps as u64).div_ceil(20));
        let lower = v.to_ascii_lowercase();
        rec = if lower.ends_with(".gif") {
            rec.gif(v, every)
        } else if lower.ends_with(".mp4") {
            let out = PathBuf::from(&v);
            let frames = out.with_extension("frames");
            let wav = var("TRINO_CAPTURE_AUDIO")
                .map(PathBuf::from)
                .unwrap_or_else(|| out.with_extension("wav"));
            let r = rec.png_dir(&frames).wav(&wav);
            mp4 = Some((out, frames, wav));
            r
        } else {
            rec.png_dir(v)
        };
        recording = true;
    }
    if let Some(a) = var("TRINO_CAPTURE_AUDIO") {
        rec = rec.wav(a);
        recording = true;
    }
    if recording {
        h.record(rec)?;
    }
    let replay = session.is_replay();
    let max = var("TRINO_SMOKE_FRAMES").and_then(|v| v.parse::<u64>().ok());
    if max.is_none() && !replay {
        eprintln!("[trino] headless: no TRINO_SMOKE_FRAMES, {DEFAULT_FRAMES} frames");
    }
    let max = max.or((!replay).then_some(DEFAULT_FRAMES));
    // A replay plays each frame with its recorded dt; this is the rest's.
    let dt = given_dt.unwrap_or(1.0 / fps as f32);
    // What a window's smoke run gives player 1: the keyboard, untouched.
    let live = PlayersInput::single(trino_core::InputState::IDLE);
    let mut rms_acc = (0f64, 0u64);
    while max.is_none_or(|m| h.steps() < m) && !h.quit_requested() {
        let Some((players, dt)) = session.input(&live, dt) else {
            break;
        };
        if let Some(p) = &mut play {
            p.pace(Duration::from_secs(1) / fps);
            p.begin_frame(&mut h.renderer, &mut h.audio, &mut h.platform);
        }
        h.step_with(&players, dt);
        crate::play::after_update(
            &mut play,
            &mut h.platform,
            &mut session,
            h.game.as_ref(),
            &players,
            dt,
        );
        for s in h.last_audio() {
            rms_acc.0 += (*s as f64) * (*s as f64);
        }
        rms_acc.1 += h.last_audio().len() as u64;
    }
    let verdict = session.finish();
    // Outputs asked for by name that couldn't be written: the run still
    // reports what it did, then fails.
    let mut failed: Option<String> = None;
    let report = match h.stop_recording() {
        Ok(r) => r,
        Err(e) => {
            failed.get_or_insert(e);
            RecordReport::default()
        }
    };
    if let Some(dir) = &report.png_dir {
        println!(
            "TRINO_CAPTURE: {} frame(s) in {}",
            report.png_frames,
            dir.display()
        );
    }
    if let Some(g) = &report.gif {
        println!(
            "TRINO_CAPTURE_VIDEO: {} ({} frames)",
            g.display(),
            report.gif_frames
        );
    }
    if let Some(a) = &report.wav {
        println!(
            "TRINO_CAPTURE_AUDIO: {} ({} frames at {} Hz)",
            a.display(),
            report.wav_frames,
            h.cfg.audio_rate
        );
    }
    if let Some((out, frames, wav)) = &mp4 {
        let fps_video = fps;
        match mp4_outcome(
            out,
            frames,
            wav,
            mux_ffmpeg(frames, Some(wav), fps_video, 1, out),
        ) {
            Ok(()) => println!("TRINO_CAPTURE_VIDEO: {}", out.display()),
            Err(e) => {
                failed.get_or_insert(e);
            }
        }
    }
    let last = h.frame();
    if let Some(path) = var("TRINO_SCREENSHOT") {
        match last.write_png(Path::new(&path)) {
            Ok(()) => println!("TRINO_SCREENSHOT: {path}"),
            Err(e) => {
                failed.get_or_insert(format!("TRINO_SCREENSHOT {path}: {e}"));
            }
        }
    }
    println!("{}", crate::texture_line(&h.renderer));
    println!("{}", crate::audio_line(&h.audio));
    let rms = if rms_acc.1 == 0 {
        0.0
    } else {
        (rms_acc.0 / rms_acc.1 as f64).sqrt()
    };
    println!(
        "TRINO_HEADLESS: game={} profile={} fps={} frames={} audio_frames={} rate={} rms={rms:.4} \
         state_hash={} frame_hash={:#018x} wall_ms={}",
        env.name,
        format!("{profile:?}").to_lowercase(),
        fps,
        h.steps(),
        h.audio_frames(),
        h.cfg.audio_rate,
        h.state_hash()
            .map_or("none".into(), |v| format!("{v:#018x}")),
        last.hash(),
        t0.elapsed().as_millis()
    );
    // The game's last call, with every output written and its state hashed.
    // However the run ended: it keeps no save, so its frame count (a smoke
    // run in a window) is no reason to leave the game out.
    if crate::closing::due(h.steps(), false, session.is_replay()) {
        crate::closing::last_call(|| h.close());
    }
    if let Some(line) = verdict
        && line.contains("diverged")
    {
        return Err(line);
    }
    if let Some(e) = failed {
        return Err(e);
    }
    println!("TRINO_RUN_OK frames={}", h.steps());
    Ok(())
}

/// The steps per second of a run with `TRINO_FIXED_DT` = `dt` (60 without
/// one): `1 / dt` rounded, for the clock and the mix only.
fn run_fps(dt: Option<f32>) -> u32 {
    dt.map(|dt| (1.0 / dt).round() as u32).unwrap_or(60).max(1)
}

/// An mp4 asked for by name: written, or an error saying why not (no
/// `ffmpeg` on the `PATH` is one; [`mux_ffmpeg`] itself returns `Ok(false)`
/// for library callers that can do without).
fn mp4_outcome(
    out: &Path,
    frames: &Path,
    wav: &Path,
    muxed: Result<bool, String>,
) -> Result<(), String> {
    match muxed {
        Ok(true) => Ok(()),
        Ok(false) => Err(format!(
            "{}: no ffmpeg on the PATH, so no mp4 (the frames are in {} and the audio in {})",
            out.display(),
            frames.display(),
            wav.display()
        )),
        Err(e) => Err(format!("{}: {e}", out.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The A/V sync rule: per-step counts add up to exactly
    /// `floor(N·rate/fps)`, at rates that don't divide evenly too.
    #[test]
    fn audio_and_clock_follow_the_frames() {
        for (rate, fps) in [(48_000, 60), (44_100, 60), (32_000, 30), (22_050, 50)] {
            let mut sum = 0;
            for i in 0..1000u64 {
                let n = audio_frames_after(i + 1, rate, fps) - audio_frames_after(i, rate, fps);
                assert!(n.abs_diff(rate as u64 / fps as u64) <= 1);
                sum += n;
                assert_eq!(sum, audio_frames_after(i + 1, rate, fps));
            }
            assert_eq!(sum, 1000 * rate as u64 / fps as u64);
        }
        assert_eq!(micros_after(60, 60), 1_000_000);
        assert_eq!(micros_after(1, 60), 16_666);
        assert_eq!(micros_after(2, 60), 33_333);
    }

    #[test]
    fn frame_hash_is_fnv1a() {
        assert_eq!(frame_hash(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(frame_hash(b"a"), 0xaf63_dc4c_8601_ec8c);
    }

    /// The streamed WAV: a valid header with the final sizes, samples
    /// clamped and in order.
    #[test]
    fn the_wav_writer_fills_its_header_at_the_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a/out.wav");
        let mut w = WavWriter::create(&path, 22_050).unwrap();
        w.write(&[0.0, 1.0, -1.0, 2.0]);
        w.write(&[0.5, -0.5]);
        let (p, frames, check) = w.finish();
        check.unwrap();
        assert_eq!((p, frames), (path.clone(), 3));
        let b = std::fs::read(&path).unwrap();
        assert_eq!(b.len(), 44 + 12);
        assert_eq!(&b[..44], &wav_header(22_050, 12));
        let s: Vec<i16> = b[44..]
            .chunks(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(s, [0, 32767, -32767, 32767, 16384, -16384]);
    }

    /// The GIF's delays keep the run's time: 60 fps one in two is
    /// 3.33 cs a frame, so three frames take 10 cs.
    #[test]
    fn gif_delays_add_up_to_the_runs_time() {
        let dir = tempfile::tempdir().unwrap();
        let mut g = GifWriter::start(dir.path().join("x.gif"), 2, 60).unwrap();
        let mut delays = Vec::new();
        for _ in 0..3 {
            let cs = |k: u64| (k as u128 * 2 * 100 + 30) / 60;
            delays.push(cs(g.sent + 1) - cs(g.sent));
            g.push(2, 2, vec![255; 16]);
        }
        assert_eq!(delays.iter().sum::<u128>(), 10);
        let (_, n) = g.finish().unwrap();
        assert_eq!(n, 3);
        let mut d = gif::DecodeOptions::new();
        d.set_color_output(gif::ColorOutput::RGBA);
        let mut r = d
            .read_info(File::open(dir.path().join("x.gif")).unwrap())
            .unwrap();
        let mut total = 0u32;
        while let Some(f) = r.read_next_frame().unwrap() {
            total += f.delay as u32;
        }
        assert_eq!(total, 10);
    }

    /// Past the size a WAV header can name, `write` stops before writing:
    /// the file stays a valid WAV of the frames that fit, and `finish`
    /// reports it.
    #[test]
    fn the_wav_writer_stops_at_its_size_limit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.wav");
        let mut w = WavWriter::create_with_limit(&path, 8_000, 16).unwrap();
        w.write(&[0.25; 6]); // 3 frames, 12 bytes
        w.write(&[0.5; 4]); // 2 more would make 20 > 16
        w.write(&[0.5; 2]); // nothing after the first refusal
        let (_, frames, check) = w.finish();
        assert_eq!(frames, 3);
        assert!(check.unwrap_err().contains("after 3 frames"));
        let b = std::fs::read(&path).unwrap();
        assert_eq!(b.len(), 44 + 12);
        assert_eq!(&b[..44], &wav_header(8_000, 12));
        // The RIFF size can't wrap past u32::MAX.
        assert_eq!(&wav_header(8_000, u32::MAX)[4..8], &u32::MAX.to_le_bytes());
    }

    /// A GIF with no frame leaves no file and is an error, and a failing
    /// output doesn't stop the others: the WAV still gets its header.
    #[test]
    fn a_failing_output_still_lets_the_others_finish() {
        let dir = tempfile::tempdir().unwrap();
        let gif = dir.path().join("none.gif");
        let wav = dir.path().join("mix.wav");
        let mut r = Recorder::new()
            .gif(&gif, 1)
            .wav(&wav)
            .start(60, 48_000)
            .unwrap();
        r.audio(&[0.5; 1600]);
        let e = r.finish().unwrap_err();
        assert!(e.contains("no frame was captured"), "{e}");
        assert!(!gif.exists(), "no empty GIF left behind");
        let b = std::fs::read(&wav).unwrap();
        assert_eq!(&b[..44], &wav_header(48_000, 3200));
        assert_eq!(b.len(), 44 + 3200);
    }

    /// PNG frames the writer couldn't write fail the recording.
    #[test]
    fn png_frames_that_could_not_be_written_fail_the_recording() {
        let dir = tempfile::tempdir().unwrap();
        let blocker = dir.path().join("blocker");
        std::fs::create_dir_all(&blocker).unwrap();
        let mut r = Recorder::new().png_dir(&blocker).start(60, 48_000).unwrap();
        // The folder turns into a file under the writer: frames can't land.
        std::fs::remove_dir(&blocker).unwrap();
        std::fs::write(&blocker, b"x").unwrap();
        r.frame(0, 2, 2, vec![0; 16]);
        let e = r.finish().unwrap_err();
        assert!(e.contains("0 of 1 PNG frames written"), "{e}");
    }

    /// `TRINO_FIXED_DT` keeps its dt for the update; only the clock and the
    /// mix step at the rounded fps.
    #[test]
    fn a_fixed_dt_keeps_its_value_and_rounds_only_the_steps() {
        assert_eq!(run_fps(None), 60);
        assert_eq!(run_fps(Some(0.018)), 56);
        assert_eq!(run_fps(Some(1.0 / 30.0)), 30);
    }

    /// An mp4 asked for by name and not written is an error that says why.
    #[test]
    fn an_mp4_without_ffmpeg_is_an_error() {
        let (out, frames, wav) = (
            Path::new("o.mp4"),
            Path::new("o.frames"),
            Path::new("o.wav"),
        );
        assert!(mp4_outcome(out, frames, wav, Ok(true)).is_ok());
        let e = mp4_outcome(out, frames, wav, Ok(false)).unwrap_err();
        assert!(e.contains("no ffmpeg") && e.contains("o.frames"), "{e}");
        assert!(mp4_outcome(out, frames, wav, Err("exit 1".into())).is_err());
    }
}
