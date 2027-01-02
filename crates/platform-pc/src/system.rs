//! PC platform services ([`trino_core::Platform`]): clock, stdout log,
//! baked blobs and a save file.
//!
//! The save lives in one file written atomically (temp file + rename) and
//! is capped at the simulated console's [`Caps::save_bytes`] — an N64
//! profile game that saves 3 KB fails on PC exactly like it would on the
//! cartridge EEPROM.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use trino_core::{
    BindDevice, BlobId, Button, Caps, DisplayInfo, DisplaySettings, GroupHolder, GroupId,
    GroupTable, InputInfo, LoadState, MemoryReport, Platform, PresetTable, QualityInfo,
    QualityPreset, QualitySettings, SaveError,
};

use crate::input::{BINDABLE, BINDINGS, InputRequest, PcInput};
use crate::quality::{HostedQuality, QualityRequest};
use crate::url::{CommandOpener, UrlOpener};
use trino_core::MAX_PLAYERS;
use trino_core::save;

/// Where [`Platform::now_micros`] comes from: the wall clock, or a clock the
/// host advances itself (a headless run: every frame exactly `dt` later,
/// however slow the machine).
#[derive(Clone, Copy, Debug)]
enum Clock {
    Wall(Instant),
    Manual(u64),
}

pub struct PcPlatform {
    clock: Clock,
    /// Leaked on insert: blobs are `'static` (see `Platform::blob`). A live
    /// reload leaks the previous version — dev-only, bounded by edits.
    blobs: HashMap<u32, &'static [u8]>,
    save_path: Option<PathBuf>,
    save_capacity: usize,
    /// What the last read found ([`Platform::save_status`]).
    save_status: trino_core::SaveStatus,
    /// What the host reports ([`Platform::display`]); `None` = fixed screen.
    display: Option<DisplayInfo>,
    /// The game's last [`Platform::set_display`], for the host to apply.
    display_request: Option<DisplaySettings>,
    /// The simulated second screen (3DS profile).
    second_screen: Option<(u16, u16)>,
    /// What the host reports about input ([`Platform::input_info`]); `None`
    /// until a host publishes it (no remapping then).
    input: Option<InputInfo>,
    pad_name: Option<String>,
    pad_family: Option<trino_core::PadFamily>,
    /// Binding labels per player, [`BINDABLE`] order: keyboard, gamepad.
    labels: [[[Option<String>; 2]; BINDINGS]; MAX_PLAYERS],
    /// The local players (issue #67), published by the host before each
    /// update.
    pub players: trino_core::HostedPlayers,
    /// The game's last rebind/cancel/reset, for the host to apply.
    input_request: Vec<InputRequest>,
    /// The simulated console's hardware tier ([`Platform::hw_tier`]).
    hw_tier: trino_core::HwTier,
    /// The quality ([`Platform::quality`] and its siblings): the console's
    /// fixed preset on a simulated console, High on the PC until a host
    /// publishes its own.
    quality: HostedQuality,
    /// The asset groups the bake holds and where each one is (issue #56):
    /// the game asks here, the host's loader (`trino_runner_pc::GroupLoader`)
    /// serves it every frame.
    groups: GroupTable,
    /// Asking for a group the package left out panics.
    strict_groups: bool,
    /// The left-out groups already told about: a game may ask every frame.
    told_groups: Vec<GroupId>,
    /// Blobs of loaded non-boot groups, freed with their group
    /// ([`Platform::group_blob`]).
    group_blobs: HashMap<u32, Vec<u8>>,
    /// Resident assets by category, kept by the host as it uploads and
    /// frees them ([`Platform::memory`]).
    memory: MemoryReport,
    /// The host's counting allocator, when it installed one.
    heap: Option<&'static dyn trino_core::mem::HeapStats>,
    /// The player's accessibility settings ([`Platform::access`]); the host
    /// loads and persists them (`<save>.access`).
    access: trino_core::HostedAccess,
    /// Achievements, stats, presence (issue #61): the host loads and
    /// persists them (`<save>.achievements`) and forwards them to a store.
    services: trino_core::HostedServices,
    /// Crash reports waiting and the player's consent to send them (the
    /// host publishes them; `None`: no crash reporting).
    crash: Option<trino_core::CrashReports>,
    crash_consent_change: Option<trino_core::CrashConsent>,
    /// The system language, read once ([`crate::language`]).
    language: Option<trino_core::LangTag>,
    /// `TRINO_UNIX_TIME` (or [`pin_clock`](Self::pin_clock)): a wall clock
    /// that starts where a test or a recording says.
    clock_pin: Option<trino_core::PinnedClock>,
    /// What each player's motors were asked to play (Bongo-Kart #180).
    rumble: trino_core::HostedRumble,
    /// Each player's motors as the host last saw them
    /// ([`publish_rumble`](Self::publish_rumble)).
    rumble_support: [trino_core::RumbleSupport; MAX_PLAYERS],
    /// Physical pixels per logical pixel, as the host last read it from the
    /// window ([`Platform::display_density`]); 1 until a host publishes.
    density: f32,
    /// The game asked to quit ([`Platform::request_quit`]); the host takes it
    /// after the frame.
    quit_requested: bool,
    /// The window lost the keyboard, as the host last said
    /// ([`set_focused`](Self::set_focused)).
    unfocused: bool,
    /// Mouse cursor visibility/lock state ([`Platform::set_cursor`], issue
    /// #221).
    cursor: trino_core::HostedCursor,
    /// The frame's uncut time ([`set_frame_seconds`](Self::set_frame_seconds)).
    frame_seconds: Option<f32>,
    /// A finger has touched the screen ([`set_touch_screen`](Self::set_touch_screen)).
    touch_screen: bool,
    /// Opens addresses for [`Platform::open_url`] (the default browser;
    /// `None`: this host can't).
    url_opener: Option<Box<dyn UrlOpener>>,
    /// The addresses the game opened, oldest first, the last
    /// [`URL_LOG`] ([`opened_urls`](Self::opened_urls)).
    opened_urls: Vec<String>,
    /// The tool that started the run ([`Platform::play_link`], ADR 0100), when
    /// the host has one to offer.
    play_link: Option<crate::HostedPlayLink>,
}

/// How many opened addresses [`PcPlatform::opened_urls`] keeps.
const URL_LOG: usize = 16;

impl PcPlatform {
    /// No save file (saves report `Unsupported`) until
    /// [`with_save_file`](Self::with_save_file).
    pub fn new(caps: &Caps) -> Self {
        PcPlatform {
            clock: Clock::Wall(Instant::now()),
            blobs: HashMap::new(),
            save_path: None,
            save_capacity: caps.save_bytes as usize,
            save_status: trino_core::SaveStatus::Unknown,
            display: None,
            display_request: None,
            second_screen: None,
            input: None,
            pad_name: None,
            pad_family: None,
            labels: Default::default(),
            players: trino_core::HostedPlayers::new(),
            input_request: Vec::new(),
            hw_tier: caps.hw_tier,
            quality: HostedQuality::new(caps),
            groups: GroupTable::new(),
            strict_groups: matches!(std::env::var("TRINO_STRICT").as_deref(), Ok("1" | "true")),
            told_groups: Vec::new(),
            group_blobs: HashMap::new(),
            memory: MemoryReport {
                ram_bytes: caps.ram_bytes,
                ..MemoryReport::default()
            },
            heap: None,
            access: trino_core::HostedAccess::new(),
            services: trino_core::HostedServices::new(trino_core::ServiceBackend::Local),
            crash: None,
            crash_consent_change: None,
            language: crate::language::detect(),
            clock_pin: std::env::var("TRINO_UNIX_TIME")
                .ok()
                .and_then(|v| v.trim().parse::<u64>().ok())
                .map(|secs| trino_core::PinnedClock::new(secs, 0)),
            rumble: trino_core::HostedRumble::new(),
            // A build with the pad layer can rumble once a pad shows up.
            rumble_support: [if cfg!(feature = "gamepad") {
                trino_core::RumbleSupport::Disconnected
            } else {
                trino_core::RumbleSupport::Unsupported
            }; MAX_PLAYERS],
            density: trino_core::density::DEFAULT,
            quit_requested: false,
            unfocused: false,
            cursor: trino_core::HostedCursor::new(caps.cursor_control),
            frame_seconds: None,
            touch_screen: false,
            url_opener: Some(Box::new(CommandOpener::system())),
            opened_urls: Vec::new(),
            play_link: None,
        }
    }

    /// Whether loading a group that the package's content profile left out
    /// panics (`TRINO_STRICT=1` at the start) instead of reading `Failed`.
    pub fn set_strict_groups(&mut self, on: bool) {
        self.strict_groups = on;
    }

    /// The host publishes the window's scale factor (winit's
    /// `scale_factor`): what [`Platform::display_density`] reports,
    /// sanitized ([`trino_core::density::sanitize`]). Call it whenever the
    /// window's scale or monitor changes.
    pub fn set_display_density(&mut self, ratio: f32) {
        self.density = trino_core::density::sanitize(ratio);
    }

    /// Whether the game asked to quit since the last call
    /// ([`Platform::request_quit`]), for the host to act on after the frame.
    pub fn take_quit_request(&mut self) -> bool {
        std::mem::take(&mut self.quit_requested)
    }

    /// Who opens [`Platform::open_url`]'s addresses: the default browser
    /// until a host says otherwise ([`crate::url::NullOpener`] for a
    /// headless run, a recording fake for a test). `None`: this host can't
    /// open addresses, and [`Platform::can_open_url`] says so.
    pub fn set_url_opener(&mut self, opener: Option<Box<dyn UrlOpener>>) {
        self.url_opener = opener;
    }

    /// The addresses the game opened (the opener accepted them), oldest
    /// first; the last 16.
    pub fn opened_urls(&self) -> &[String] {
        &self.opened_urls
    }

    /// From now on [`Platform::now_micros`] (and every timer on it: rumble,
    /// a pinned [`unix_seconds`](Platform::unix_seconds)) moves only by
    /// [`advance_clock`](Self::advance_clock), starting at `start_us`.
    /// A headless run (`trino_runner_pc::headless`) starts it at 0 and
    /// advances it by each frame's `dt`, so the game sees the same clock on
    /// any machine. Set it before [`pin_clock`](Self::pin_clock), which
    /// reads it.
    pub fn set_manual_clock(&mut self, start_us: u64) {
        self.clock = Clock::Manual(start_us);
    }

    /// Move a manual clock `us` microseconds on (no-op on the wall clock).
    pub fn advance_clock(&mut self, us: u64) {
        if let Clock::Manual(t) = &mut self.clock {
            *t = t.saturating_add(us);
        }
    }

    /// Whether the clock is the host's ([`set_manual_clock`](Self::set_manual_clock)).
    pub fn is_manual_clock(&self) -> bool {
        matches!(self.clock, Clock::Manual(_))
    }

    /// The wall clock reads `secs` now and runs from there
    /// ([`Platform::unix_seconds`]; `TRINO_UNIX_TIME` does it at start-up).
    pub fn pin_clock(&mut self, secs: u64) {
        self.clock_pin = Some(trino_core::PinnedClock::new(secs, self.now_micros()));
    }

    /// Send the game's rumble requests to the pads and learn which players'
    /// pads can rumble (Bongo-Kart #180). Hosts call it once a frame, after
    /// the game's update.
    pub fn publish_rumble(&mut self, input: &mut PcInput) {
        while let Some((player, r, ms)) = self.rumble.take_sent() {
            input.rumble(player, r, ms);
        }
        for (p, s) in self.rumble_support.iter_mut().enumerate() {
            *s = input.rumble_support(p as u8);
        }
    }

    /// Say what player `player`'s motors can do, for a host whose pads
    /// aren't [`PcInput`]'s (a store's controller layer) or a test.
    /// [`publish_rumble`](Self::publish_rumble) overwrites it every frame.
    pub fn set_rumble_support(&mut self, player: u8, support: trino_core::RumbleSupport) {
        if let Some(s) = self.rumble_support.get_mut(player as usize) {
            *s = support;
        }
    }

    /// The next rumble the game asked for (player, scaled strengths, ms),
    /// for a host that sends it itself instead of
    /// [`publish_rumble`](Self::publish_rumble).
    pub fn take_rumble(&mut self) -> Option<(u8, trino_core::Rumble, u32)> {
        self.rumble.take_sent()
    }

    /// The folder [`Platform::save_image`] writes into: `images/` beside the
    /// save file (`None` without one).
    pub fn images_dir(&self) -> Option<PathBuf> {
        let save = self.save_path.as_ref()?;
        Some(
            save.parent()
                .unwrap_or(std::path::Path::new(""))
                .join("images"),
        )
    }

    /// The host's saved achievements and stats, at start-up (not a change
    /// to persist).
    pub fn load_services(&mut self, state: trino_core::AchievementState) {
        self.services.load(state);
    }

    /// The state to persist, once per change.
    pub fn take_services_change(&mut self) -> Option<trino_core::AchievementState> {
        self.services.take_change()
    }

    /// What a store (Steam) must hear about, once.
    pub fn take_store_events(&mut self) -> trino_core::services::StoreEvents {
        self.services.take_store_events()
    }

    /// A store took over: say what it does.
    pub fn set_services_info(&mut self, info: trino_core::ServicesInfo) {
        self.services.set_info(info);
    }

    /// The host's crash reporting: reports waiting, consent, an endpoint.
    pub fn set_crash_reports(&mut self, reports: Option<trino_core::CrashReports>) {
        self.crash = reports;
    }

    /// The consent the game set since the last call (the host persists it).
    pub fn take_crash_consent(&mut self) -> Option<trino_core::CrashConsent> {
        self.crash_consent_change.take()
    }

    /// Replace the system language (tests, a host that knows better).
    pub fn set_system_language(&mut self, language: Option<trino_core::LangTag>) {
        self.language = language;
    }

    /// The groups and their states, for the host's loader.
    pub fn groups_mut(&mut self) -> &mut GroupTable {
        &mut self.groups
    }

    /// A non-boot group's blob arrived (its group is loading).
    pub fn insert_group_blob(&mut self, id: BlobId, bytes: Vec<u8>) {
        self.group_blobs.insert(id.0, bytes);
    }

    /// Free a group blob; returns its bytes.
    pub fn remove_group_blob(&mut self, id: BlobId) -> usize {
        self.group_blobs.remove(&id.0).map_or(0, |b| b.len())
    }

    /// The resident-asset counts the host keeps ([`Platform::memory`]).
    pub fn memory_mut(&mut self) -> &mut MemoryReport {
        &mut self.memory
    }

    /// Report `heap`'s use as the heap (`#[global_allocator] static A:
    /// trino_core::mem::Counting<std::alloc::System>`).
    pub fn set_heap(&mut self, heap: &'static dyn trino_core::mem::HeapStats) {
        self.heap = Some(heap);
    }

    /// The host simulates a console's tier (`TRINO_SIM=n64x|3dsnew`, the
    /// editor's Game view): what [`Platform::hw_tier`] answers.
    pub fn set_hw_tier(&mut self, tier: trino_core::HwTier) {
        self.hw_tier = tier;
    }

    /// The frame's time before the host cut it, for
    /// [`Platform::frame_seconds`]: a host says it before each update. `None`
    /// (a replay, a fixed step): the update's own `dt`.
    pub fn set_frame_seconds(&mut self, seconds: Option<f32>) {
        self.frame_seconds = seconds;
    }

    /// The window's focus, for [`Platform::focused`]: a host says it each
    /// frame ([`PcInput::take_focused`]) and immediately on focus events.
    pub fn set_focused(&mut self, focused: bool) {
        self.unfocused = !focused;
        self.cursor.set_focused(focused);
    }

    /// Next cursor action to apply to the OS window (issue #221).
    pub fn take_cursor_action(&mut self) -> Option<trino_core::CursorAction> {
        self.cursor.take_action()
    }

    /// Record whether the OS window granted a [`trino_core::LockAction::Acquire`]
    /// request so [`Platform::cursor`] tells the truth (issue #221).
    pub fn on_cursor_lock_result(&mut self, acquired: bool) {
        if acquired {
            self.cursor.on_lock_acquired();
        } else {
            self.cursor.on_lock_denied();
        }
    }

    /// A click or key press happened: re-arm a refused `Locked` request so the
    /// next cursor sync retries acquiring the grab (issue #221).
    pub fn on_cursor_user_gesture(&mut self) {
        self.cursor.on_user_gesture();
    }

    /// For [`Platform::has_touch_screen`]: a host says it each frame
    /// ([`PcInput::has_touch`]).
    pub fn set_touch_screen(&mut self, present: bool) {
        self.touch_screen = present;
    }

    /// The host publishes the input backend's state: support, a pending
    /// rebind, the pad's name and every binding's label.
    pub fn publish_input(&mut self, input: &PcInput) {
        self.input = Some(input.info());
        self.pad_name = input.gamepad_name();
        self.pad_family = input.gamepad_family();
        for (p, labels) in self.labels.iter_mut().enumerate() {
            let bindings = input.bindings_for(p as u8);
            for (i, b) in BINDABLE.iter().enumerate() {
                labels[i] = [
                    bindings.label(*b, BindDevice::Keyboard),
                    bindings.label(*b, BindDevice::Gamepad),
                ];
            }
        }
    }

    /// Replace the gamepad label of `button` (a store's controller names its
    /// own: Steam Input's origins).
    pub fn set_gamepad_label(&mut self, button: trino_core::Button, label: Option<String>) {
        if let Some(i) = BINDABLE.iter().position(|b| *b == button) {
            self.labels[0][i][1] = label;
        }
    }

    /// The next rebind, cancel, reset or key binding the game asked for,
    /// in the order it asked (the host applies them all after the frame).
    pub fn take_input_request(&mut self) -> Option<InputRequest> {
        (!self.input_request.is_empty()).then(|| self.input_request.remove(0))
    }

    /// The host says the renderer has a second screen (3DS profile).
    pub fn set_second_screen(&mut self, size: Option<(u16, u16)>) {
        self.second_screen = size;
    }

    /// The host publishes the quality in effect and how it got there
    /// (`None`: fixed, the game's requests are dropped).
    pub fn set_quality_info(&mut self, info: Option<QualityInfo>) {
        self.quality.publish(info);
    }

    /// The project's presets (`assets/quality.ron`, baked to
    /// `quality/presets`).
    pub fn set_quality_presets(&mut self, table: PresetTable) {
        self.quality.set_presets(table);
    }

    /// The game's last quality request, for the host to apply after the
    /// frame.
    pub fn take_quality_request(&mut self) -> Option<QualityRequest> {
        self.quality.take_request()
    }

    /// The host's saved (or forced) accessibility settings, at start-up.
    pub fn load_access(&mut self, settings: trino_core::AccessSettings) {
        self.access.load(settings);
    }

    /// The settings the game changed since the last call, for the host to
    /// persist.
    pub fn take_access_change(&mut self) -> Option<trino_core::AccessSettings> {
        self.access.take_change()
    }

    /// The host publishes the display state (window, monitor, picture).
    pub fn set_display_info(&mut self, info: Option<DisplayInfo>) {
        self.display = info;
    }

    /// The settings the game asked for since the last call, if any.
    pub fn take_display_request(&mut self) -> Option<DisplaySettings> {
        self.display_request.take()
    }

    /// Persist saves at `path` (created on first write).
    pub fn with_save_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.save_path = Some(path.into());
        self
    }

    /// Offer the game a play link ([`Platform::play_link`]), or none.
    pub fn set_play_link(&mut self, link: Option<crate::HostedPlayLink>) {
        self.play_link = link;
    }

    /// The link the host keeps filling, when there is one.
    pub fn hosted_play_link(&mut self) -> Option<&mut crate::HostedPlayLink> {
        self.play_link.as_mut()
    }

    /// Register (or replace — live reload) a blob.
    pub fn insert_blob(&mut self, id: BlobId, bytes: Vec<u8>) {
        self.blobs.insert(id.0, Box::leak(bytes.into_boxed_slice()));
    }
}

impl PcPlatform {
    /// A group a packaging profile left out: say so, strict mode refusing.
    fn tell_left_out(&mut self, group: GroupId) {
        // Lenient tells once per group; strict refuses every time.
        if !self.groups.knows(group)
            && (self.strict_groups || !self.told_groups.contains(&group))
            && let Some(blob) = self.blob(BlobId::from_path(trino_core::group::LEFT_OUT))
            && let Some((profile, name)) = trino_core::group::left_out(blob, group)
        {
            let text = format!("asset group `{name}` is not in this package (profile `{profile}`)");
            if self.strict_groups {
                panic!("strict mode: {text}");
            }
            eprintln!("[trino] {text}");
            self.told_groups.push(group);
        }
    }
}

impl Platform for PcPlatform {
    fn now_micros(&self) -> u64 {
        match self.clock {
            Clock::Wall(start) => start.elapsed().as_micros() as u64,
            Clock::Manual(t) => t,
        }
    }

    fn unix_seconds(&self) -> Option<u64> {
        if let Some(pin) = &self.clock_pin {
            return Some(pin.read(self.now_micros()));
        }
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .ok()
            .map(|d| d.as_secs())
    }

    fn rumble(&mut self, player: u8, low: f32, high: f32, ms: u32) {
        if self.rumble_support(player) == trino_core::RumbleSupport::Unsupported {
            return;
        }
        let scale = self.access.get().rumble_factor();
        let now = self.now_micros();
        self.rumble.request(player, low, high, ms, now, scale);
    }

    fn rumble_state(&self, player: u8) -> trino_core::Rumble {
        self.rumble.state(player, self.now_micros())
    }

    fn rumble_support(&self, player: u8) -> trino_core::RumbleSupport {
        self.rumble_support
            .get(player as usize)
            .copied()
            .unwrap_or_default()
    }

    fn save_image(&mut self, name: &str, image: &trino_core::RgbaImage) -> Result<(), SaveError> {
        let dir = self.images_dir().ok_or(SaveError::Unsupported)?;
        crate::image::write_png(&dir, name, image)
    }

    fn frame_seconds(&self, dt: f32) -> f32 {
        self.frame_seconds.unwrap_or(dt)
    }

    fn focused(&self) -> bool {
        !self.unfocused
    }

    fn set_cursor(&mut self, mode: trino_core::CursorMode) {
        self.cursor.set(mode);
    }

    fn cursor(&self) -> trino_core::CursorMode {
        self.cursor.effective()
    }

    fn has_touch_screen(&self) -> bool {
        self.touch_screen
    }

    fn display_density(&self) -> f32 {
        self.density
    }

    fn can_quit(&self) -> bool {
        true
    }

    fn request_quit(&mut self) {
        self.quit_requested = true;
    }

    fn can_open_url(&self) -> bool {
        self.url_opener.is_some()
    }

    fn open_url(&mut self, url: &str) -> Result<(), trino_core::OpenUrlError> {
        trino_core::url::check(url)?;
        let opener = self
            .url_opener
            .as_mut()
            .ok_or(trino_core::OpenUrlError::Unsupported)?;
        opener.open(url)?;
        if self.opened_urls.len() == URL_LOG {
            self.opened_urls.remove(0);
        }
        self.opened_urls.push(url.to_string());
        Ok(())
    }

    fn load_group(&mut self, group: GroupId) -> LoadState {
        self.load_group_for(group, GroupHolder::Game)
    }

    fn unload_group(&mut self, group: GroupId) {
        self.groups.request_unload(group);
    }

    fn load_group_for(&mut self, group: GroupId, by: GroupHolder) -> LoadState {
        self.tell_left_out(group);
        self.groups.request_hold(group, by)
    }

    fn unload_group_for(&mut self, group: GroupId, by: GroupHolder) {
        self.groups.release(group, by);
    }

    fn group_state(&self, group: GroupId) -> LoadState {
        self.groups.state(group)
    }

    fn group_blob(&self, id: BlobId) -> Option<&[u8]> {
        match self.group_blobs.get(&id.0) {
            Some(b) => Some(b),
            None => self.blob(id),
        }
    }

    fn play_link(&mut self) -> Option<&mut dyn trino_core::PlayLink> {
        self.play_link
            .as_mut()
            .map(|l| l as &mut dyn trino_core::PlayLink)
    }

    fn memory(&self) -> MemoryReport {
        let clamp = |v: usize| v.min(u32::MAX as usize) as u32;
        let (heap_used, heap_peak) = self
            .heap
            .map_or((0, 0), |h| (clamp(h.used()), clamp(h.peak())));
        MemoryReport {
            heap_used,
            heap_peak,
            groups_resident: self.groups.resident(),
            groups_loading: self.groups.loading(),
            ..self.memory
        }
    }

    fn hw_tier(&self) -> trino_core::HwTier {
        self.hw_tier
    }

    fn trace_platform(&self) -> trino_core::trace::TracePlatform {
        trino_core::trace::TracePlatform::Pc
    }

    fn system_language(&self) -> Option<trino_core::LangTag> {
        self.language
    }

    fn log(&self, message: &str) {
        println!("{message}");
        remember_log(message);
    }

    fn crash_reports(&self) -> Option<trino_core::CrashReports> {
        self.crash
    }

    fn set_crash_consent(&mut self, consent: trino_core::CrashConsent) {
        if let Some(c) = &mut self.crash
            && c.consent != consent
        {
            c.consent = consent;
            self.crash_consent_change = Some(consent);
        }
    }

    fn blob(&self, id: BlobId) -> Option<&'static [u8]> {
        self.blobs.get(&id.0).copied()
    }

    fn save_capacity(&self) -> usize {
        if self.save_path.is_some() {
            self.save_capacity
        } else {
            0
        }
    }

    fn save_read(&mut self, buf: &mut [u8]) -> Result<usize, SaveError> {
        let path = self.save_path.as_ref().ok_or(SaveError::Unsupported)?;
        let mut scratch = vec![0u8; save::slot_file_len(self.save_capacity)];
        let r = save::read_host_slot_files(&mut SaveFiles(path), buf, &mut scratch)?;
        self.save_status = r.status;
        Ok(r.len)
    }

    fn save_write(&mut self, data: &[u8]) -> Result<(), SaveError> {
        let path = self.save_path.as_ref().ok_or(SaveError::Unsupported)?;
        if data.len() > self.save_capacity {
            return Err(SaveError::TooLarge {
                len: data.len(),
                capacity: self.save_capacity,
            });
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|_| SaveError::Io)?;
        }
        let mut scratch = vec![0u8; save::slot_file_len(self.save_capacity)];
        let mut file = vec![0u8; save::slot_file_len(data.len())];
        let w = save::write_host_slot_files(&mut SaveFiles(path), data, &mut scratch, &mut file)?;
        if w.backup_failed {
            self.log("[trino] save: could not keep a copy of the damaged save; continuing");
        }
        Ok(())
    }

    fn save_status(&self) -> trino_core::SaveStatus {
        self.save_status
    }

    fn save_corrupted_backup(&self) -> bool {
        self.save_path
            .as_ref()
            .is_some_and(|p| SaveFiles(p).corrupted_path().is_file())
    }

    fn save_fault(&mut self, fault: trino_core::SaveFault) -> Result<(), SaveError> {
        let path = self.save_path.as_ref().ok_or(SaveError::Unsupported)?;
        let mut scratch = vec![0u8; save::slot_file_len(self.save_capacity)];
        match save::host_slot_files_fault(&mut SaveFiles(path), fault, &mut scratch)? {
            true => Ok(()),
            false => Err(SaveError::Io),
        }
    }

    fn display(&self) -> Option<DisplayInfo> {
        self.display
    }

    fn second_screen(&self) -> Option<(u16, u16)> {
        self.second_screen
    }

    fn trace_hooks(&self) -> Option<trino_core::trace::TraceAttach> {
        crate::trace_attach::attach()
    }

    fn set_display(&mut self, settings: DisplaySettings) {
        if self.display.is_some() {
            self.display_request = Some(settings);
        }
    }

    fn access(&self) -> trino_core::AccessSettings {
        self.access.get()
    }

    fn services(&self) -> Option<&trino_core::HostedServices> {
        Some(&self.services)
    }

    fn services_mut(&mut self) -> Option<&mut trino_core::HostedServices> {
        Some(&mut self.services)
    }

    fn set_access(&mut self, settings: trino_core::AccessSettings) {
        self.access.set(settings);
    }

    fn quality(&self) -> QualitySettings {
        self.quality.settings()
    }

    fn set_quality(&mut self, settings: QualitySettings) {
        self.quality.request(settings);
    }

    fn quality_preset(&self, preset: QualityPreset) -> Option<QualitySettings> {
        self.quality.preset(preset)
    }

    fn quality_info(&self) -> Option<QualityInfo> {
        self.quality.info()
    }

    fn detect_quality(&mut self) {
        self.quality.detect();
    }

    fn input_info(&self) -> Option<InputInfo> {
        self.input
    }

    fn gamepad_name(&self) -> Option<&str> {
        self.pad_name.as_deref()
    }

    fn gamepad_family(&self) -> Option<trino_core::PadFamily> {
        self.pad_family
    }

    fn binding_label_for(&self, player: u8, button: Button, device: BindDevice) -> Option<&str> {
        let i = BINDABLE.iter().position(|b| *b == button)?;
        self.labels.get(player as usize)?[i][device as usize].as_deref()
    }

    fn rebind_player(&mut self, player: u8, button: Button, device: BindDevice) {
        if self.input.is_some() && (player as usize) < MAX_PLAYERS {
            self.input_request
                .push(InputRequest::Rebind(player, button, device));
        }
    }

    fn rebind_key(&mut self, player: u8, button: Button, key: trino_core::Key) -> bool {
        let Some(code) = crate::input::key_code_for(key) else {
            return false;
        };
        if self.input.is_none() || player as usize >= MAX_PLAYERS {
            return false;
        }
        self.input_request
            .push(InputRequest::BindKey(player, button, code));
        true
    }

    fn hosted_players(&self) -> Option<&trino_core::HostedPlayers> {
        Some(&self.players)
    }

    fn hosted_players_mut(&mut self) -> Option<&mut trino_core::HostedPlayers> {
        Some(&mut self.players)
    }

    fn cancel_rebind(&mut self) {
        if self.input.is_some() {
            self.input_request.push(InputRequest::Cancel);
        }
    }

    fn reset_bindings(&mut self) {
        if self.input.is_some() {
            self.input_request.push(InputRequest::Reset);
        }
    }
}

/// Accessibility settings as a small text file (`key=value` lines, with a
/// comment), so players can read and fix it by hand.
pub fn access_settings_to_text(s: &trino_core::AccessSettings) -> String {
    let mut out = String::from("# Trino accessibility settings (issue #60)\n");
    let _ = s.write_text(&mut out);
    out
}

/// Parse [`access_settings_to_text`]; unknown or broken lines keep the
/// default.
pub fn access_settings_from_text(text: &str) -> trino_core::AccessSettings {
    trino_core::AccessSettings::parse_text(trino_core::AccessSettings::DEFAULT, text)
}

/// The PC's save slots (issue #68): `<save>.a` and `<save>.b` beside the
/// save path, each written to a flushed temp file and renamed over the
/// slot, so a crash leaves the old slot or the new one. The save path
/// itself is the save from before slot files (raw bytes), read only when
/// no slot is intact; it stays as it is.
pub struct SaveFiles<'a>(pub &'a std::path::Path);

impl SaveFiles<'_> {
    /// Slot `slot`'s file (0 = A, 1 = B).
    pub fn slot_path(&self, slot: u8) -> PathBuf {
        let mut p = self.0.as_os_str().to_owned();
        p.push(if slot == 0 { ".a" } else { ".b" });
        PathBuf::from(p)
    }

    /// Single copy kept aside when both slots are damaged before a write
    /// replaces them (issue #221).
    pub fn corrupted_path(&self) -> PathBuf {
        let mut p = self.0.as_os_str().to_owned();
        p.push(".corrupted");
        PathBuf::from(p)
    }

    fn tmp_of(p: &std::path::Path) -> PathBuf {
        let mut t = p.as_os_str().to_owned();
        t.push(".tmp");
        PathBuf::from(t)
    }

    /// Write `bytes` to `path` via a flushed temp file and rename. Removes
    /// the temp file on any write/sync/rename failure so a half-written file
    /// (for instance on a full disk) never lingers behind.
    fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<(), SaveError> {
        use std::io::Write;
        let tmp = Self::tmp_of(path);
        let write_result = (|| -> std::io::Result<()> {
            let mut f = std::fs::File::create(&tmp)?;
            f.write_all(bytes)?;
            f.sync_all()?;
            Ok(())
        })();
        if write_result.is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Err(SaveError::Io);
        }
        if std::fs::rename(&tmp, path).is_err() {
            let _ = std::fs::remove_file(&tmp);
            return Err(SaveError::Io);
        }
        // Best-effort directory sync on POSIX so the rename entry survives
        // a sudden power loss.
        #[cfg(unix)]
        if let Some(dir) = path.parent()
            && !dir.as_os_str().is_empty()
            && let Ok(d) = std::fs::File::open(dir)
        {
            let _ = d.sync_all();
        }
        Ok(())
    }
}

fn read_into(path: &std::path::Path, buf: &mut [u8]) -> Result<Option<usize>, SaveError> {
    match std::fs::read(path) {
        Ok(bytes) => {
            let n = bytes.len().min(buf.len());
            buf[..n].copy_from_slice(&bytes[..n]);
            Ok(Some(bytes.len()))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(SaveError::Io),
    }
}

impl save::SlotStore for SaveFiles<'_> {
    fn read_slot(&mut self, slot: u8, buf: &mut [u8]) -> Result<Option<usize>, SaveError> {
        let p = self.slot_path(slot);
        match read_into(&p, buf)? {
            Some(n) => Ok(Some(n)),
            // A crash between the flushed temp file and the rename: the
            // temp file is complete (its checksum says so either way).
            None => read_into(&Self::tmp_of(&p), buf),
        }
    }

    fn write_slot(&mut self, slot: u8, bytes: &[u8]) -> Result<(), SaveError> {
        Self::write_atomic(&self.slot_path(slot), bytes)
    }

    fn read_legacy(&mut self, buf: &mut [u8]) -> Result<Option<usize>, SaveError> {
        match read_into(self.0, buf)? {
            Some(n) => Ok(Some(n)),
            None => read_into(&self.0.with_extension("tmp"), buf),
        }
    }
}

impl save::HostSlotStore for SaveFiles<'_> {
    fn keep_corrupted(&mut self, bytes: &[u8]) -> Result<(), SaveError> {
        Self::write_atomic(&self.corrupted_path(), bytes)
    }

    fn copy_corrupted_slot(&mut self, slot: u8, _scratch: &mut [u8]) -> Result<(), SaveError> {
        // Copy the whole file regardless of the active profile's scratch size
        // (e.g. a 200 KB PC save opened under a 64 KB console profile).
        let p = self.slot_path(slot);
        let bytes = match std::fs::read(&p) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                match std::fs::read(Self::tmp_of(&p)) {
                    Ok(b) => b,
                    Err(e2) if e2.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                    Err(_) => return Err(SaveError::Io),
                }
            }
            Err(_) => return Err(SaveError::Io),
        };
        if !bytes.is_empty() {
            self.keep_corrupted(&bytes)?;
        }
        Ok(())
    }
}

/// Display settings as a small text file (`key=value` lines), so players
/// can read and fix it by hand.
pub fn display_settings_to_text(s: &DisplaySettings) -> String {
    format!(
        "fullscreen={}\nwindow={}x{}\npixel_scale={}\nui_scale={}\n",
        s.fullscreen as u8, s.window_w, s.window_h, s.pixel_scale, s.ui_scale
    )
}

/// Parse [`display_settings_to_text`]; unknown or broken lines keep the
/// default.
pub fn display_settings_from_text(text: &str) -> DisplaySettings {
    let mut s = DisplaySettings::DEFAULT;
    for line in text.lines() {
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let v = v.trim();
        match k.trim() {
            "fullscreen" => s.fullscreen = v == "1" || v == "true",
            "window" => {
                if let Some((w, h)) = v.split_once('x')
                    && let (Ok(w), Ok(h)) = (w.parse(), h.parse())
                {
                    s.window_w = w;
                    s.window_h = h;
                }
            }
            "pixel_scale" => s.pixel_scale = v.parse().unwrap_or(0).min(16),
            "ui_scale" => s.ui_scale = v.parse().unwrap_or(0).min(8),
            _ => {}
        }
    }
    s
}

/// The achievements and stats as text (`<save>.achievements`): unlocked
/// ones by API name, stats as `stat.<NAME>=<value>`, so an edited table
/// (a new achievement in the middle before shipping) still reads right.
pub fn services_to_text(
    state: &trino_core::AchievementState,
    table: &trino_core::AchievementTable<'_>,
) -> String {
    let mut out = String::from("# Trino achievements and stats (issue #61)\n");
    let unlocked: Vec<&str> = table
        .iter()
        .filter(|a| state.is_unlocked(a.index))
        .map(|a| a.api)
        .collect();
    out.push_str(&format!("unlocked={}\n", unlocked.join(",")));
    for s in table.stats() {
        out.push_str(&format!("stat.{}={}\n", s.api, state.stat(s.index)));
    }
    out
}

/// Parse [`services_to_text`] against `table`; unknown names and broken
/// lines are skipped.
pub fn services_from_text(
    text: &str,
    table: &trino_core::AchievementTable<'_>,
) -> trino_core::AchievementState {
    let mut state = trino_core::AchievementState::EMPTY;
    for line in text.lines() {
        let Some((k, v)) = line.trim().split_once('=') else {
            continue;
        };
        if k == "unlocked" {
            for name in v.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                if let Some(i) = table.index(trino_core::AchievementId::new(name)) {
                    state.set_unlocked(i, true);
                }
            }
        } else if let Some(name) = k.strip_prefix("stat.")
            && let Some(i) = table.stat_index(trino_core::StatId::new(name))
            && let Ok(v) = v.trim().parse::<i32>()
        {
            state.set_stat(i, v);
        }
    }
    state
}

/// Lines of `Platform::log` a crash report carries.
pub const LOG_LINES: usize = 200;

static LOG: std::sync::Mutex<std::collections::VecDeque<String>> =
    std::sync::Mutex::new(std::collections::VecDeque::new());

/// Keep `message`'s lines among the last [`LOG_LINES`] (what a crash report
/// shows).
pub fn remember_log(message: &str) {
    let Ok(mut log) = LOG.lock() else { return };
    for line in message.lines().filter(|l| !l.is_empty()) {
        if log.len() == LOG_LINES {
            log.pop_front();
        }
        log.push_back(line.chars().take(400).collect());
    }
}

/// The last [`LOG_LINES`] lines logged, oldest first.
pub fn recent_log() -> Vec<String> {
    LOG.lock()
        .map(|l| l.iter().cloned().collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A manual clock moves only when the host says, and the timers on it
    /// (rumble, a pinned wall clock) follow it.
    #[test]
    fn a_manual_clock_moves_only_when_advanced() {
        let mut p = PcPlatform::new(&Caps::PC);
        assert!(!p.is_manual_clock());
        p.set_manual_clock(0);
        p.pin_clock(1_000);
        let t0 = p.now_micros();
        assert_eq!(t0, 0);
        std::thread::sleep(std::time::Duration::from_millis(5));
        assert_eq!(p.now_micros(), t0, "the wall clock does not leak in");
        p.advance_clock(16_667);
        assert_eq!(p.now_micros(), t0 + 16_667);
        assert_eq!(p.unix_seconds(), Some(1_000));
        p.advance_clock(2_000_000);
        assert_eq!(p.unix_seconds(), Some(1_002));
        // Rumble timers run on it too.
        p.set_rumble_support(0, trino_core::RumbleSupport::Ready);
        p.rumble(0, 1.0, 1.0, 100);
        assert!(p.rumble_state(0).low > 0.0);
        p.advance_clock(99_000);
        assert!(p.rumble_state(0).low > 0.0);
        p.advance_clock(2_000);
        assert_eq!(p.rumble_state(0).low, 0.0, "100 ms of host time later");
        // The wall clock ignores advances.
        let mut w = PcPlatform::new(&Caps::PC);
        let a = w.now_micros();
        w.advance_clock(10_000_000);
        assert!(w.now_micros() < a + 10_000_000);
    }

    #[test]
    fn blobs_by_handle() {
        let mut p = PcPlatform::new(&Caps::N64);
        let id = BlobId::from_path("blobs/level");
        assert!(p.blob(id).is_none());
        p.insert_blob(id, b"abc".to_vec());
        assert_eq!(p.blob(id), Some(&b"abc"[..]));
    }

    #[test]
    fn display_settings_round_trip_and_requests() {
        let s = DisplaySettings {
            fullscreen: false,
            window_w: 1600,
            window_h: 900,
            pixel_scale: 2,
            ui_scale: 3,
        };
        assert_eq!(display_settings_from_text(&display_settings_to_text(&s)), s);
        assert_eq!(
            display_settings_from_text("garbage\nwindow=axb\n"),
            DisplaySettings::DEFAULT
        );
        // Requests only exist where the host reports a display.
        let mut p = PcPlatform::new(&Caps::PC);
        p.set_display(s);
        assert_eq!(p.take_display_request(), None);
        p.set_display_info(Some(DisplayInfo {
            settings: DisplaySettings::DEFAULT,
            output: (1920, 1080),
            monitor: (1920, 1080),
            screen: (640, 360),
            pixel_scale: 3,
        }));
        p.set_display(s);
        assert_eq!(p.take_display_request(), Some(s));
        assert_eq!(p.take_display_request(), None);
    }

    #[test]
    fn quality_is_fixed_until_a_host_publishes_it() {
        use trino_core::{GpuClass, QualitySource};
        // A simulated console: its fixed preset, requests dropped.
        let mut n64 = PcPlatform::new(&Caps::N64);
        assert_eq!(n64.quality(), QualitySettings::fixed(QualityPreset::Low));
        let n3ds = PcPlatform::new(&Caps::N3DS_NEW);
        assert_eq!(n3ds.quality().preset, QualityPreset::Medium);
        n64.set_quality(QualitySettings::ULTRA);
        n64.detect_quality();
        assert_eq!(n64.take_quality_request(), None);
        assert_eq!(n64.quality_preset(QualityPreset::Low), None);
        assert_eq!(n64.quality_info(), None);
        // The PC: High until its host publishes, then requests go through.
        let mut pc = PcPlatform::new(&Caps::PC);
        assert_eq!(pc.quality(), QualitySettings::HIGH);
        let table = PresetTable::parse("[low]\nrender_scale=0.6\n");
        pc.set_quality_presets(table);
        pc.set_quality_info(Some(QualityInfo {
            settings: QualitySettings::MEDIUM,
            scale: 0.9,
            detected: Some(QualityPreset::Medium),
            source: QualitySource::Detected,
            gpu: GpuClass::Integrated,
            handheld: false,
            gpu_us: 12_000,
        }));
        assert_eq!(pc.quality(), QualitySettings::MEDIUM);
        assert_eq!(pc.quality_info().unwrap().scale, 0.9);
        assert_eq!(
            pc.quality_preset(QualityPreset::Low).unwrap().render_scale,
            0.6
        );
        assert_eq!(pc.quality_preset(QualityPreset::Custom), None);
        pc.set_quality(QualitySettings {
            render_scale: 7.0,
            ..QualitySettings::LOW
        });
        let Some(QualityRequest::Set(q)) = pc.take_quality_request() else {
            panic!("no request");
        };
        assert_eq!(q.render_scale, 2.0, "requests are clamped");
        pc.detect_quality();
        assert_eq!(pc.take_quality_request(), Some(QualityRequest::Detect));
        assert_eq!(pc.take_quality_request(), None);
    }

    /// `<save>.achievements` keeps names, so it survives a table that
    /// grew; the platform's defaults unlock through the baked table.
    #[test]
    fn services_text_round_trip_and_platform_defaults() {
        use trino_core::services::table::{self, AchievementRecord, StatRecord};
        use trino_core::{AchievementId, AchievementTable, StatId};
        let ach = [
            AchievementRecord {
                api: "A",
                name: "a",
                description: "a",
                icon: 0,
                hidden: false,
                stat: None,
            },
            AchievementRecord {
                api: "B",
                name: "b",
                description: "b",
                icon: 0,
                hidden: false,
                stat: Some((0, 5)),
            },
        ];
        let stats = [StatRecord {
            api: "N",
            min: 0,
            max: 10,
            increment_only: false,
        }];
        let mut blob = vec![0u8; table::encoded_len(&ach, &stats, &[])];
        table::encode(&ach, &stats, &[], &mut blob).unwrap();
        let mut p = PcPlatform::new(&Caps::PC);
        p.insert_blob(table::BLOB, blob.clone());
        let t = AchievementTable::parse(&blob).unwrap();
        p.unlock(AchievementId::new("A"));
        assert!(p.is_unlocked(AchievementId::new("A")));
        p.set_stat(StatId::new("N"), 7);
        assert!(
            p.is_unlocked(AchievementId::new("B")),
            "threshold 5 reached"
        );
        assert_eq!(p.stat(StatId::new("N")), 7);
        assert_eq!(p.next_unlock(), Some(0));
        let state = p.take_services_change().unwrap();
        let text = services_to_text(&state, &t);
        assert!(
            text.contains("unlocked=A,B") && text.contains("stat.N=7"),
            "{text}"
        );
        assert_eq!(services_from_text(&text, &t), state);
        // Unknown names are skipped.
        let other = services_from_text("unlocked=Z,B\nstat.Q=3\nnoise", &t);
        assert!(other.is_unlocked(1) && !other.is_unlocked(0));
    }

    #[test]
    fn save_round_trip_and_budget() {
        let dir = std::env::temp_dir().join(format!("trino-save-{}", std::process::id()));
        let path = dir.join("game.sav");
        let mut p = PcPlatform::new(&Caps::N64).with_save_file(&path);
        assert_eq!(p.save_capacity(), 2048);
        let mut buf = [0u8; 16];
        assert_eq!(p.save_read(&mut buf), Ok(0), "no save yet");
        p.save_write(b"hello").unwrap();
        assert_eq!(p.save_read(&mut buf), Ok(5));
        assert_eq!(&buf[..5], b"hello");
        assert_eq!(
            p.save_write(&[0u8; 4096]),
            Err(SaveError::TooLarge {
                len: 4096,
                capacity: 2048
            })
        );
        let mut none = PcPlatform::new(&Caps::N64);
        assert_eq!(none.save_write(b"x"), Err(SaveError::Unsupported));
        assert_eq!(none.save_capacity(), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A game may ask for a cut group every frame (`CellGroups::stream`): the
    /// log says it once per group, and the answer stays `Failed`.
    #[test]
    fn a_group_the_package_left_out_is_told_once() {
        let mut p = PcPlatform::new(&Caps::PC);
        p.strict_groups = false;
        p.insert_blob(
            BlobId::from_path(trino_core::group::LEFT_OUT),
            b"demo\nlevel2\nlevel3\n".to_vec(),
        );
        let [two, three, unknown] = ["level2", "level3", "typo"].map(GroupId::from_name);
        for _ in 0..3 {
            for g in [two, three, unknown] {
                assert_eq!(p.load_group(g), LoadState::Failed);
            }
        }
        assert_eq!(p.told_groups, [two, three]);
    }

    /// In strict mode, asking for a group excluded by the package's content
    /// profile panics naming both the group and the profile (even if lenient
    /// mode already logged it earlier); kept groups and unrelated unknown
    /// groups do not trigger the profile panic.
    #[test]
    fn a_group_the_package_left_out_panics_in_strict_mode() {
        use std::panic::{AssertUnwindSafe, catch_unwind};

        let mut p = PcPlatform::new(&Caps::PC);
        let [kept, cut, unknown] = ["level1", "level2", "typo"].map(GroupId::from_name);
        assert!(p.groups_mut().add(kept));
        p.insert_blob(
            BlobId::from_path(trino_core::group::LEFT_OUT),
            b"demo\nlevel2\n".to_vec(),
        );

        // Lenient mode: warns once and returns Failed so the game can keep running.
        p.set_strict_groups(false);
        assert!(matches!(p.load_group(kept), LoadState::Loading { .. }));
        assert_eq!(p.load_group(cut), LoadState::Failed);
        assert_eq!(p.load_group(cut), LoadState::Failed);
        assert_eq!(p.told_groups, [cut]);

        // Strict mode: panics with group + profile name, even after lenient logged it.
        p.set_strict_groups(true);
        assert_eq!(p.load_group(unknown), LoadState::Failed);
        let err = catch_unwind(AssertUnwindSafe(|| p.load_group(cut)))
            .expect_err("strict mode let an excluded profile group pass");
        let text = err.downcast_ref::<String>().cloned().unwrap_or_default();
        assert!(
            text.contains("strict mode") && text.contains("`level2`") && text.contains("`demo`"),
            "{text}"
        );
    }
}
