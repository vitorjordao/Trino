//! OS-level services a game may need, abstracted per platform: the clock,
//! debug logging, baked data blobs and save data.
//!
//! Apps hand a `&mut dyn Platform` to [`crate::Game::update_with`] every
//! frame; games that never need these services just implement
//! [`crate::Game::update`].

/// Handle to a baked data blob (`[blobs.*]` in the manifest, logical path
/// `blobs/<name>`; baked scenes are `scenes/<name>`). Bytes are delivered
/// as-is on every target — level data, dialogue tables, baked scenes.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct BlobId(pub u32);

impl BlobId {
    pub const fn from_path(logical_path: &str) -> Self {
        BlobId(crate::asset::asset_id(logical_path))
    }
}

/// Why a save operation failed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SaveError {
    /// The platform has no save medium (or none was detected — e.g. an N64
    /// cartridge without EEPROM).
    Unsupported,
    /// Data larger than [`Platform::save_capacity`].
    TooLarge { len: usize, capacity: usize },
    /// The medium reported an error.
    Io,
}

/// What the last [`Platform::save_read`] found (issue #68). Saves are the
/// only data from outside the build — EEPROM wear, SD corruption, a player
/// editing a file, a cloud sync — so a read never fails on damaged data: it
/// returns the newest intact save and says which case it was.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SaveStatus {
    /// No read yet, or a platform without slots (the trait's default).
    #[default]
    Unknown,
    /// The medium holds no save: a first boot, or a blank medium.
    Empty,
    /// The newest save read back intact.
    Ok,
    /// The newest save was damaged (a torn write, bit rot, a bad sync) and
    /// the one before it was read: the player lost their last save. Tell
    /// them, and save again soon (the next write replaces the damaged slot).
    RecoveredFromBackup,
    /// Saves were found but none is intact: the read returned 0 bytes and
    /// the game starts from its defaults. The next write repairs the medium.
    Corrupted,
    /// A host slot file carries a `"T3"` format version newer than this build
    /// understands (issue #221, ADR 0079). The game is told so it does not
    /// mistake the read for `Ok`, and the future-version slot is copied aside
    /// before any write replaces it.
    UnsupportedVersion,
}

impl SaveStatus {
    pub const fn label(self) -> &'static str {
        match self {
            SaveStatus::Unknown => "unknown",
            SaveStatus::Empty => "empty",
            SaveStatus::Ok => "ok",
            SaveStatus::RecoveredFromBackup => "recovered-from-backup",
            SaveStatus::Corrupted => "corrupted",
            SaveStatus::UnsupportedVersion => "unsupported-version",
        }
    }
}

/// Damage a test does to the save medium on purpose (issue #68's `save
/// recovery` self-test step, `cargo xtask save corrupt`), as a power cut or
/// bit rot would. [`Platform::save_fault`] applies it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SaveFault {
    /// Flip one bit in the newest save's body (bit rot, a bad cloud sync).
    FlipNewest,
    /// Cut the newest save's body in half where it lies (a write torn by a
    /// power cut on a medium written in place).
    TearNewest,
    /// Flip a bit in every save on the medium.
    FlipAll,
}

/// How a PC window shows the game. Consoles have one fixed screen and
/// ignore it ([`Platform::display`] returns `None` there).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DisplaySettings {
    /// Borderless fullscreen on the current monitor (else a window).
    pub fullscreen: bool,
    /// Window client size in physical pixels (0 × 0 = fit the monitor).
    pub window_w: u16,
    pub window_h: u16,
    /// Pixel scale: the game renders at the output size divided by this
    /// (integer, so the upscale stays crisp). 0 = auto (about 300–600
    /// lines, see the backend).
    pub pixel_scale: u8,
    /// Interface scale in quarters: 4 is 100%, 6 is 150%, 8 is 200%; 0 =
    /// auto (100%). The UI system applies it on top of its whole-pixel fit
    /// ([`interface_scale`](Self::interface_scale),
    /// `UiEnv::with_interface_scale`).
    pub ui_scale: u8,
}

impl DisplaySettings {
    /// The first-run default: fullscreen at the monitor's size, auto
    /// scales.
    pub const DEFAULT: DisplaySettings = DisplaySettings {
        fullscreen: true,
        window_w: 0,
        window_h: 0,
        pixel_scale: 0,
        ui_scale: 0,
    };

    /// The interface scale as a factor (`ui_scale` / 4; auto is 1).
    pub fn interface_scale(&self) -> f32 {
        match self.ui_scale {
            0 => 1.0,
            n => n as f32 * 0.25,
        }
    }
}

impl Default for DisplaySettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The display as the platform reports it (PC only).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct DisplayInfo {
    /// What is in effect (after the last [`Platform::set_display`]).
    pub settings: DisplaySettings,
    /// The window's client area (or the fullscreen output), physical px.
    pub output: (u16, u16),
    /// The monitor the window is on, physical px.
    pub monitor: (u16, u16),
    /// The game's picture: the internal resolution it renders at.
    pub screen: (u16, u16),
    /// The pixel scale in effect (the auto value resolved).
    pub pixel_scale: u8,
}

/// Which bindings a remapping screen edits: the keyboard's or the
/// gamepads'.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BindDevice {
    Keyboard = 0,
    Gamepad = 1,
}

/// The gamepads a PC host can see.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GamepadStatus {
    /// Built without gamepad support, or the system's pad layer would not
    /// start (Linux without udev access, for one): keyboard and mouse only.
    Unsupported,
    /// Supported; none connected.
    Disconnected,
    /// At least one connected.
    Connected,
}

/// Input as a PC host reports it ([`Platform::input_info`]; `None` on
/// consoles, whose buttons are fixed).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct InputInfo {
    pub gamepad: GamepadStatus,
    /// A rebind waiting for its key or pad button ([`Platform::rebind`]).
    pub capturing: Option<(crate::Button, BindDevice)>,
}

pub trait Platform {
    /// Monotonic time in microseconds since an arbitrary epoch.
    fn now_micros(&self) -> u64;

    /// Wall-clock seconds since 1970-01-01 00:00 UTC ([`crate::clock`],
    /// Bongo-Kart #182): for dates (a daily challenge, a save's timestamp),
    /// never for timing or inside a simulation a replay repeats (read it once
    /// and keep it). The PC and the Web read UTC; the 3DS and an N64 with a
    /// cartridge clock read the player's local time counted as UTC. `None`
    /// where there is no clock (the default; an N64 cartridge without one).
    fn unix_seconds(&self) -> Option<u64> {
        None
    }

    /// Debug logging. Routed to stdout on PC, ISViewer on N64, the debug
    /// channel on 3DS.
    fn log(&self, message: &str);

    /// Bytes of a baked blob, or `None` if the handle is unknown. Blobs are
    /// loaded at boot and never freed, hence `'static`: game state can keep
    /// borrowing them (a `BakedScene`, its node names and tags) across
    /// frames. On PC a live reload leaks the previous version (dev only).
    fn blob(&self, _id: BlobId) -> Option<&'static [u8]> {
        None
    }

    /// Bytes available for save data (0 = no save medium). The N64 budget
    /// is the cartridge EEPROM (512 B or 2 KB), so design saves for that.
    fn save_capacity(&self) -> usize {
        0
    }

    /// Read the save into `buf`; returns how many bytes were stored by the
    /// last [`save_write`](Self::save_write) (0 = no save yet). Reads at
    /// most `buf.len()` bytes.
    fn save_read(&mut self, _buf: &mut [u8]) -> Result<usize, SaveError> {
        Err(SaveError::Unsupported)
    }

    /// Replace the save with `data` (atomic where the medium allows).
    fn save_write(&mut self, _data: &[u8]) -> Result<(), SaveError> {
        Err(SaveError::Unsupported)
    }

    /// What the last [`save_read`](Self::save_read) found: an intact save,
    /// none, a fallback to the previous save, or damage everywhere
    /// ([`SaveStatus`]). The default (a platform without save slots) is
    /// [`SaveStatus::Unknown`].
    fn save_status(&self) -> SaveStatus {
        SaveStatus::Unknown
    }

    /// Whether a copy of an unreadable save was kept aside before the next
    /// write replaced it (`<save>.corrupted` on the PC, `<key>.corrupted` on
    /// the Web; issue #221). The game can tell the player the evidence is
    /// still on disk while starting over from defaults. Always `false` on
    /// the consoles and by default.
    fn save_corrupted_backup(&self) -> bool {
        false
    }

    /// Damage the save medium on purpose ([`SaveFault`]) — for recovery
    /// tests only (the self-test's `save recovery` step). The default has
    /// no medium to damage: [`SaveError::Unsupported`].
    fn save_fault(&mut self, _fault: SaveFault) -> Result<(), SaveError> {
        Err(SaveError::Unsupported)
    }

    /// Start replacing the save with `data` without stalling the frame:
    /// then call [`save_step`](Self::save_step) once per frame until it
    /// returns `Ok(true)`. Until then [`save_read`](Self::save_read) still
    /// returns the previous save, and a power cut keeps it. A new
    /// `save_begin` replaces an unfinished one. The default writes it all
    /// now (files are fast); the N64 spreads its EEPROM blocks (~7.5 ms per
    /// 8 bytes) over frames.
    fn save_begin(&mut self, data: &[u8]) -> Result<(), SaveError> {
        self.save_write(data)
    }

    /// Continue a [`save_begin`](Self::save_begin): spend about `budget_us`
    /// (at least one unit of progress per call). `Ok(true)` once the save
    /// is complete — and also when nothing is pending.
    fn save_step(&mut self, _budget_us: u32) -> Result<bool, SaveError> {
        Ok(true)
    }

    /// Hooks that record a game's zones into the host's trace ring when the
    /// game links its own copy of `trino-core` (a hot-reloaded dylib under
    /// `cargo xtask watch pc --trace`; issue #79, #105 item 4).
    /// `export_game!` adopts them ([`crate::trace::adopt`]). `None` by
    /// default: one binary, one ring.
    fn trace_hooks(&self) -> Option<crate::trace::TraceAttach> {
        None
    }

    /// The second screen's size (3DS touch screen, or the PC's 3DS profile),
    /// known at update time (the renderer's
    /// [`second_screen`](crate::Renderer::second_screen) is the same).
    fn second_screen(&self) -> Option<(u16, u16)> {
        None
    }

    /// Which variant of the console the game runs on ([`crate::HwTier`],
    /// ADR 0020): `Expanded` on an N64 with the Expansion Pak and on a New
    /// 3DS / New 2DS XL, detected at boot; `Base` everywhere else (and on
    /// the PC unless `TRINO_SIM=n64x|3dsnew` simulates a tier). The
    /// renderer's [`caps`](crate::Renderer::caps) is that tier's table.
    /// Branch on it at update time; content picks its tier variants as data.
    fn hw_tier(&self) -> crate::HwTier {
        crate::HwTier::Base
    }

    /// The target this platform is, as a trace names it ([`crate::trace`],
    /// issue #62): `Pc` on the PC whatever console look it simulates, `N64`,
    /// `N3ds`, `Web`. `Unknown` for a backend that doesn't say (tests).
    fn trace_platform(&self) -> crate::trace::TracePlatform {
        crate::trace::TracePlatform::Unknown
    }

    /// The language the system is set to ([`crate::i18n`], issue #59): the
    /// OS locale on the PC (`TRINO_LANG` overrides it), `navigator.language`
    /// on the Web, the system setting on the 3DS (a bare language, `pt`,
    /// with no region). `None` on the N64, which has no such setting: the
    /// game's default language, then the player's saved choice
    /// ([`Localizer::pick`](crate::Localizer::pick)).
    fn system_language(&self) -> Option<crate::LangTag> {
        None
    }

    /// The window/monitor/picture sizes and display settings, on platforms
    /// where they can change (PC). `None` on consoles.
    fn display(&self) -> Option<DisplayInfo> {
        None
    }

    /// Ask for new display settings (PC; a no-op elsewhere). The host
    /// applies them after the frame and calls [`crate::Game::resize`] when
    /// the picture's size changes; it also persists them.
    fn set_display(&mut self, _settings: DisplaySettings) {}

    /// Physical pixels per logical (CSS) pixel of the screen the game is on
    /// ([`crate::density`], issue #200): the browser's `devicePixelRatio`,
    /// the window's scale factor on the PC (1.25 at "125 %", 2 on a Retina
    /// display), **1** on the consoles, whose one fixed screen has no such
    /// setting. It can change while the game runs (a window dragged to
    /// another monitor, a browser zoomed): read it each frame you lay out.
    ///
    /// Always finite and in [`density::MIN`](crate::density::MIN)..=
    /// [`MAX`](crate::density::MAX). Size touch targets with
    /// [`density::picture_px`](crate::density::picture_px), which also
    /// divides by [`DisplayInfo::pixel_scale`]. The picture's own size is
    /// [`display`](Self::display); this is only how big a finger is.
    fn display_density(&self) -> f32 {
        crate::density::DEFAULT
    }

    /// Does the game's window (PC) or page (Web) have the keyboard? When it
    /// loses it, the backend lets go of every key and mouse button and
    /// cancels every finger (pads keep reporting), so nothing stays stuck,
    /// and nothing clicks ([`InputState::pointer_cancelled`]
    /// (crate::InputState::pointer_cancelled)). Every loss reads `false` for
    /// a frame at least, even one that was over before the next frame.
    /// Always `true` on the consoles. It is the host's state, not part of the
    /// input a recording holds: use it to pause or mute, not to decide what
    /// the simulation does.
    fn focused(&self) -> bool {
        true
    }

    /// Ask the host to show, hide or lock the mouse cursor
    /// ([`crate::CursorMode`], issue #221, ADR 0080). Applied on the PC and
    /// the Web (`Caps::cursor_control`); a documented no-op on the consoles
    /// (the default). When the window loses focus or the game panics, the
    /// host restores [`CursorMode::Normal`] so the player is never trapped.
    /// Note: rollback netplay runs updates on `Neutral`, which does not
    /// forward `set_cursor`; games should restore [`CursorMode::Normal`]
    /// before entering an online session or manage cursor state outside the
    /// rollback step.
    fn set_cursor(&mut self, _mode: crate::CursorMode) {}

    /// The cursor mode currently in effect ([`crate::CursorMode::Normal`] by
    /// default, on consoles, whenever focus is lost, and while a
    /// [`CursorMode::Locked`] request is pending or refused by the OS/browser).
    fn cursor(&self) -> crate::CursorMode {
        crate::CursorMode::Normal
    }

    /// How long the frame really took, in seconds, when the update got `dt`:
    /// the host cuts a long one before the game sees it
    /// ([`crate::frame_time`]). For time that must follow the clock (a menu's
    /// fade, a cooldown outside the simulation), not for the simulation: it
    /// is **not in a recording**. It is `dt` itself where nothing else is
    /// known: the consoles (they keep the cut), online play (the game runs on
    /// [`Neutral`](crate::replay::Neutral), at the session's step), a replay,
    /// a headless run and a fixed step (`TRINO_FIXED_DT`).
    ///
    /// The first frame after the tab was hidden (or the window minimized,
    /// where the system stops drawing it) lasts all the time away.
    fn frame_seconds(&self, dt: f32) -> f32 {
        dt
    }

    /// Is there a touch screen, so on-screen controls make sense? The Web:
    /// `navigator.maxTouchPoints`, or a finger seen. The PC: only once a
    /// finger has landed (the windowing library can't ask). The 3DS: always
    /// (one finger). The N64: never. A touch laptop has one and is not
    /// [`mobile`](Self::is_mobile). Draw by it, don't simulate by it: it
    /// isn't recorded, so a replay answers for the machine replaying it (a
    /// headless one: `false`).
    fn has_touch_screen(&self) -> bool {
        false
    }

    /// Is this a phone or a tablet? Only the Web can be (its browser says
    /// so); the PC and the consoles answer `false`.
    fn is_mobile(&self) -> bool {
        false
    }

    /// Whether [`request_quit`](Self::request_quit) can end the game: `true`
    /// on the PC, `false` in a browser (a page can't close its tab), on the
    /// N64 (no operating system to return to) and on the 3DS. Show a "Quit"
    /// entry only when it is.
    fn can_quit(&self) -> bool {
        false
    }

    /// Ask the host to end the game, as the window's close button does. The
    /// host finishes the frame, writes what it persists (settings, saves
    /// already written stay) and exits; the game gets
    /// [`Game::closing`](crate::Game::closing) and no other update. A documented no-op where [`can_quit`](Self::can_quit) is
    /// `false` (the default), so a game may call it everywhere.
    fn request_quit(&mut self) {}

    /// Whether [`open_url`](Self::open_url) can open a page: `true` on the
    /// PC and the Web, `false` on the consoles. Show a link only when it is.
    fn can_open_url(&self) -> bool {
        false
    }

    /// Open a web address outside the game: the system's default browser on
    /// the PC, a new tab on the Web. `Ok` means the request was handed over;
    /// the page loads on its own time and the game keeps running.
    ///
    /// Only `http` and `https` addresses pass [`crate::url::check`]
    /// (`Invalid` otherwise, on every platform that can open one). **A
    /// browser opens a tab only for a player's click, key press or tap:**
    /// call this in the update that sees the press, not later, or the Web
    /// answers [`NeedsGesture`](crate::OpenUrlError::NeedsGesture). The
    /// consoles, and the default, answer `Unsupported`: nothing happens.
    ///
    /// ```ignore
    /// if input.pressed(Button::A) && platform.can_open_url() {
    ///     match platform.open_url("https://example.com/feedback") {
    ///         Ok(()) => {}
    ///         Err(OpenUrlError::NeedsGesture) => {} // try on the next press
    ///         Err(_) => {}                          // show the address as text
    ///     }
    /// }
    /// ```
    fn open_url(&mut self, _url: &str) -> Result<(), crate::OpenUrlError> {
        Err(crate::OpenUrlError::Unsupported)
    }

    /// The quality settings in effect ([`crate::quality`], issue #55): what
    /// the player chose or the first launch's calibration picked on the PC
    /// and the Web, a fixed preset on the consoles (the N64 and the 3DS
    /// `Low`, the New 3DS `Medium`, nothing scaled:
    /// [`QualitySettings::fixed`](crate::QualitySettings::fixed)). Games
    /// read it instead of branching per platform: `lod_bias` and
    /// `particle_scale` for content, the rest for an options page. The
    /// default is the consoles' `Low`.
    fn quality(&self) -> crate::QualitySettings {
        crate::QualitySettings::fixed(crate::QualityPreset::Low)
    }

    /// Ask for new quality settings (PC and Web; a documented no-op on the
    /// consoles, whose preset is fixed). The host applies them after the
    /// frame (render scale, dynamic resolution, MSAA, AO, anisotropy,
    /// sharpening, frame limit) and persists them.
    fn set_quality(&mut self, _settings: crate::QualitySettings) {}

    /// What a named preset means on this platform: the project's
    /// `assets/quality.ron` over the built-in values on the PC and the Web
    /// (an options page shows and applies these). `None` on the consoles
    /// and for `Custom`.
    fn quality_preset(&self, _preset: crate::QualityPreset) -> Option<crate::QualitySettings> {
        None
    }

    /// The quality as the host sees it (PC and Web): the live render scale,
    /// the calibration's pick, the GPU class, a handheld. `None` on the
    /// consoles.
    fn quality_info(&self) -> Option<crate::QualityInfo> {
        None
    }

    /// Run the calibration again ("Detect again" on an options page): the
    /// host renders its built-in scene at each preset after the frame and
    /// applies the highest that holds the frame rate (PC; a no-op
    /// elsewhere).
    fn detect_quality(&mut self) {}

    /// The player's accessibility settings ([`crate::access`], issue #60):
    /// color vision, text scale, high contrast, captions, reduced motion,
    /// the flash guard, hold-to-toggle. The PC and the Web keep them for the
    /// player (`<save>.access`, `localStorage`); the consoles keep them for
    /// the session (a game stores [`AccessSettings::pack`](crate::AccessSettings::pack)
    /// in its save to keep them longer). The default — a platform that keeps
    /// nothing — is [`AccessSettings::DEFAULT`](crate::AccessSettings::DEFAULT).
    fn access(&self) -> crate::AccessSettings {
        crate::AccessSettings::DEFAULT
    }

    /// Change the accessibility settings. They apply at once (the next
    /// `access()` returns them, clamped); the PC and the Web persist them
    /// after the frame. A documented no-op on a platform that keeps none
    /// (the default).
    fn set_access(&mut self, _settings: crate::AccessSettings) {}

    /// The players this backend's host publishes ([`crate::players`], issue
    /// #67): every backend returns its [`HostedPlayers`](crate::HostedPlayers)
    /// and the methods below work through it. `None` (the default): a
    /// platform that hosts no players (a test fake), where
    /// [`players`](Self::players) reports nobody connected.
    fn hosted_players(&self) -> Option<&crate::HostedPlayers> {
        None
    }

    fn hosted_players_mut(&mut self) -> Option<&mut crate::HostedPlayers> {
        None
    }

    /// Every local player's input this frame: the N64's four controller
    /// ports, the PC's and the Web's keyboard and pads by seat, the 3DS's
    /// one player. Player 0 is the `input` the game's update receives. A
    /// platform without players (the default) reports
    /// [`PlayersInput::NONE`](crate::PlayersInput::NONE): nobody connected.
    fn players(&self) -> &crate::PlayersInput {
        match self.hosted_players() {
            Some(h) => h.players(),
            None => &crate::PlayersInput::NONE,
        }
    }

    /// The seats this machine plays, a bit per seat (issue #117): what the
    /// camera, the HUD and the touch screen should follow. Locally (one
    /// machine, any number of pads) it is every connected seat; in a network
    /// session only this machine's own, so two peers each follow their own
    /// player while every seat's input reaches both sims. Never empty: seat
    /// 0 (`0b0001`) when nobody is plugged or the platform hosts no players.
    ///
    /// **Presentation only.** Peers differ here by design, so a game reads
    /// it into state it neither hashes ([`Game::state_hash`](crate::Game::state_hash))
    /// nor lets touch the sim; [`crate::first_seat`] picks the one a shared
    /// view follows.
    fn local_seats(&self) -> u8 {
        self.hosted_players().map_or(1, |h| h.local_seats())
    }

    /// The controllers the host sees, with their seats and their own input
    /// (an assignment screen reads them: [`crate::Join`]). Empty where the
    /// players come from a recording or a network session.
    fn input_devices(&self) -> &[crate::InputDevice] {
        match self.hosted_players() {
            Some(h) => h.devices(),
            None => &[],
        }
    }

    /// How the host seats its devices ([`crate::PlayerSetup`]; one player,
    /// every device on it, by default).
    fn player_setup(&self) -> crate::PlayerSetup {
        self.hosted_players()
            .map_or(crate::PlayerSetup::SINGLE, |h| h.setup())
    }

    /// Take up to `setup.max` players (applied by the host after the frame;
    /// [`input_devices`](Self::input_devices) shows it at once).
    fn set_player_setup(&mut self, setup: crate::PlayerSetup) {
        if let Some(h) = self.hosted_players_mut() {
            h.request(crate::PlayersRequest::Setup(setup));
        }
    }

    /// Seat `device` on player `seat` (`None`: it plays for nobody).
    fn assign_player(&mut self, device: crate::DeviceId, seat: Option<u8>) {
        if let Some(h) = self.hosted_players_mut() {
            h.request(crate::PlayersRequest::Assign(device, seat));
        }
    }

    /// Unseat every keyboard and pad (console ports keep their players).
    fn clear_players(&mut self) {
        if let Some(h) = self.hosted_players_mut() {
            h.request(crate::PlayersRequest::Clear);
        }
    }

    /// The input bindings' state, on platforms where they can be remapped
    /// (PC). `None` on consoles.
    fn input_info(&self) -> Option<InputInfo> {
        None
    }

    /// The first connected gamepad's name, as the system reports it.
    fn gamepad_name(&self) -> Option<&str> {
        None
    }

    /// The first connected gamepad's family ([`crate::PadFamily`], issue
    /// #86): Xbox, PlayStation, Nintendo, 8BitDo or generic, detected by the
    /// PC from the pad's USB ids and name, by the Web from `Gamepad.id`.
    /// A menu prints its buttons with it ([`crate::PadFamily::button_glyph`]).
    /// `None` without a pad, and on the consoles, whose buttons are fixed
    /// and known to the game (the N64's A/B/C, the 3DS's Nintendo layout).
    fn gamepad_family(&self) -> Option<crate::PadFamily> {
        None
    }

    /// What `button` is bound to on `device` ("Z", "Enter", "LB"…), for a
    /// remapping screen. `None` when unbound or not remappable. Player 0's
    /// bindings ([`binding_label_for`](Self::binding_label_for)).
    fn binding_label(&self, button: crate::Button, device: BindDevice) -> Option<&str> {
        self.binding_label_for(0, button, device)
    }

    /// [`binding_label`](Self::binding_label) for local player `player`
    /// (each player's devices use that player's bindings).
    fn binding_label_for(
        &self,
        _player: u8,
        _button: crate::Button,
        _device: BindDevice,
    ) -> Option<&str> {
        None
    }

    /// Bind `button` on `device` to the next key or pad button pressed (PC;
    /// a no-op elsewhere). The host applies it after the frame, reports it
    /// in [`input_info`](Self::input_info) while it waits, and persists the
    /// bindings. Player 0's ([`rebind_player`](Self::rebind_player)).
    fn rebind(&mut self, button: crate::Button, device: BindDevice) {
        self.rebind_player(0, button, device);
    }

    /// [`rebind`](Self::rebind) for local player `player`: the next press on
    /// any device becomes that player's binding.
    fn rebind_player(&mut self, _player: u8, _button: crate::Button, _device: BindDevice) {}

    /// Drop a rebind still waiting for its press.
    fn cancel_rebind(&mut self) {}

    /// Back to the default bindings (persisted too).
    fn reset_bindings(&mut self) {}

    /// Bind `button` to `key` on player `player`'s keyboard at once, without
    /// waiting for a press (a game's own remapping screen, Bongo-Kart #183):
    /// no other button keeps the key, and the host persists it like a
    /// [`rebind_player`](Self::rebind_player). `false` where it changes
    /// nothing: a platform without key bindings (the default, the consoles),
    /// or a key with a fixed role there (WASD is the stick, Escape, F1–F8,
    /// …; see `trino_platform_pc::input`). A game's own actions remap on every
    /// target through [`crate::ActionMap`].
    fn rebind_key(&mut self, _player: u8, _button: crate::Button, _key: crate::Key) -> bool {
        false
    }

    /// Play player `player`'s controller motors ([`crate::rumble`],
    /// Bongo-Kart #180): `low` the heavy motor, `high` the light one, 0..=1,
    /// for `ms` milliseconds; a new call replaces the last, 0 ms or both 0
    /// stops. Scaled by [`AccessSettings::rumble`](crate::AccessSettings::rumble)
    /// (0 % plays nothing). PC gamepads with force feedback, the Web's
    /// `vibrationActuator`, the N64's Rumble Pak (on/off, so strength becomes
    /// a duty cycle); nothing where [`rumble_support`](Self::rumble_support)
    /// is `Unsupported` (the default, the 3DS).
    fn rumble(&mut self, _player: u8, _low: f32, _high: f32, _ms: u32) {}

    /// What player `player`'s motors play now, after the setting's scale
    /// ([`Rumble::OFF`](crate::Rumble::OFF) once the request ran out, and
    /// always where rumble is unsupported).
    fn rumble_state(&self, _player: u8) -> crate::Rumble {
        crate::Rumble::OFF
    }

    /// Whether player `player`'s rumble can be felt: show the vibration
    /// option only when it isn't `Unsupported`.
    fn rumble_support(&self, _player: u8) -> crate::RumbleSupport {
        crate::RumbleSupport::Unsupported
    }

    /// Keep an image for the player (Bongo-Kart #183, [`crate::image`]): the
    /// PC writes `<save folder>/images/<name>.png`, the Web downloads
    /// `<name>.png`. `name` is 1..=64 ASCII letters, digits, `-`, `_`
    /// ([`crate::image::image_name_ok`]); a bad name or image is
    /// `SaveError::Io`. `Unsupported` where nothing can be kept (the
    /// default, the consoles).
    fn save_image(&mut self, _name: &str, _image: &crate::RgbaImage) -> Result<(), SaveError> {
        Err(SaveError::Unsupported)
    }

    /// Start loading an asset group, or poll one ([`crate::group`], issue
    /// #56): never blocks. The first call on an unloaded group queues it and
    /// returns `Loading { progress: 0 }`; the backend then reads it a time
    /// slice per frame ([`crate::Caps::load_budget_us`]) and later calls
    /// return its progress, then `Ready`. `boot` is always ready; a group
    /// this build doesn't hold is `Failed`. The default (a backend without
    /// groups) knows only `boot`.
    fn load_group(&mut self, group: crate::GroupId) -> crate::LoadState {
        self.group_state(group)
    }

    /// Free an asset group's memory (a load in progress is cancelled). It
    /// reads as `Unloaded` at once and its assets stop drawing; the memory
    /// is back before the next frame's update. `boot` stays, and so does a
    /// group a story or `CellGroups` still holds, until they let go.
    fn unload_group(&mut self, _group: crate::GroupId) {}

    /// [`load_group`](Self::load_group) for a part of the engine that holds
    /// groups of its own (a story's panels, `CellGroups`): the group stays
    /// until every holder lets go with
    /// [`unload_group_for`](Self::unload_group_for), whoever asked first. A
    /// story's load goes before the others, one already half done too, which
    /// keeps what it read and goes on after. The default is a plain load.
    fn load_group_for(
        &mut self,
        group: crate::GroupId,
        _by: crate::GroupHolder,
    ) -> crate::LoadState {
        self.load_group(group)
    }

    /// `by` lets go of a group it asked for with
    /// [`load_group_for`](Self::load_group_for). The default unloads it.
    fn unload_group_for(&mut self, group: crate::GroupId, _by: crate::GroupHolder) {
        self.unload_group(group);
    }

    /// Where a group is, without asking for it.
    fn group_state(&self, group: crate::GroupId) -> crate::LoadState {
        if group == crate::GroupId::BOOT {
            crate::LoadState::Ready
        } else {
            crate::LoadState::Failed
        }
    }

    /// Bytes of a blob in any loaded group, boot included: borrowed from the
    /// platform, valid until its group unloads (copy what must outlive the
    /// frame, or look it up again). [`blob`](Self::blob) stays the `'static`
    /// boot-only path.
    fn group_blob(&self, id: BlobId) -> Option<&[u8]> {
        self.blob(id)
    }

    /// The services' state this backend holds ([`crate::services`], issue
    /// #61): every backend returns its [`HostedServices`](crate::HostedServices)
    /// and the methods below work through it. `None` (the default): a
    /// platform without services, where they are no-ops.
    fn services(&self) -> Option<&crate::HostedServices> {
        None
    }

    fn services_mut(&mut self) -> Option<&mut crate::HostedServices> {
        None
    }

    /// What this platform's services do: where achievements live, whether
    /// the store draws its own popups, syncs saves, shows presence.
    fn services_info(&self) -> crate::ServicesInfo {
        self.services()
            .map_or(crate::ServicesInfo::NONE, |s| s.info())
    }

    /// Unlock an achievement of `assets/achievements.ron` (once; unknown
    /// ids are ignored). The PC and the Web persist it after the frame; a
    /// Steam launch also unlocks it on Steam. The N64 and the 3DS keep it
    /// for the session: the game's save holds it
    /// ([`achievements`](Self::achievements)`().pack_for(..)`).
    fn unlock(&mut self, achievement: crate::AchievementId) {
        let table = crate::services::table_of(self);
        if let Some(s) = self.services_mut() {
            s.unlock(&table, achievement);
        }
    }

    /// Is `achievement` unlocked?
    fn is_unlocked(&self, achievement: crate::AchievementId) -> bool {
        let table = crate::services::table_of(self);
        table
            .index(achievement)
            .is_some_and(|i| self.achievements().is_unlocked(i))
    }

    /// Set a stat (clamped to its range; an increment-only stat keeps its
    /// highest value) and unlock the achievements whose threshold it
    /// reaches.
    fn set_stat(&mut self, stat: crate::StatId, value: i32) {
        let table = crate::services::table_of(self);
        if let Some(s) = self.services_mut() {
            s.set_stat(&table, stat, value);
        }
    }

    /// A stat's value (0 when unknown).
    fn stat(&self, stat: crate::StatId) -> i32 {
        let table = crate::services::table_of(self);
        table
            .stat_index(stat)
            .map_or(0, |i| self.achievements().stat(i))
    }

    /// Every achievement's bit and every stat, by table index: what an
    /// in-game list draws ([`crate::AchievementList`]) and what a console
    /// save stores ([`AchievementState::pack_for`](crate::AchievementState::pack_for)).
    fn achievements(&self) -> crate::AchievementState {
        self.services()
            .map_or(crate::AchievementState::EMPTY, |s| *s.state())
    }

    /// Give back a saved state (the game's console save after loading it):
    /// unlocked bits add up, increment-only stats keep the higher value,
    /// no popups. Harmless where the platform keeps its own copy (it
    /// merges).
    fn restore_achievements(&mut self, saved: &crate::AchievementState) {
        let table = crate::services::table_of(self);
        if let Some(s) = self.services_mut() {
            s.restore(&table, saved);
        }
    }

    /// Lock every achievement and zero the stats (tests, a debug menu, the
    /// editor's Play mode). On Steam it resets the account's too.
    fn reset_achievements(&mut self) {
        if let Some(s) = self.services_mut() {
            s.reset();
        }
    }

    /// The oldest unlock not shown yet, by table index
    /// ([`crate::AchievementToast::update`] takes them).
    fn next_unlock(&mut self) -> Option<usize> {
        self.services_mut().and_then(|s| s.next_unlock())
    }

    /// What friends see the player doing: a key of the table's `presence`
    /// list and its arguments (Steam rich presence; a documented no-op
    /// elsewhere, kept for [`services`](Self::services) readers).
    fn set_presence(&mut self, key: crate::StrKey, args: &[crate::Arg<'_>]) {
        if let Some(s) = self.services_mut() {
            s.set_presence(crate::Presence::new(key, args));
        }
    }

    /// The game just saved: a store with cloud saves may sync now (Steam
    /// Cloud uploads the save directory when the game exits; the hint
    /// commits the stats and the files sooner). A no-op elsewhere.
    fn cloud_sync_hint(&mut self) {
        if let Some(s) = self.services_mut() {
            s.cloud_sync_hint();
        }
    }

    /// Crash reports (issue #61): how many earlier runs left one, the
    /// player's consent to send them, whether the package names somewhere to
    /// send them. A game asks once ([`CrashReports::should_ask`](crate::CrashReports::should_ask))
    /// and answers with [`set_crash_consent`](Self::set_crash_consent).
    /// `None` on the consoles and the Web (no reports) — the default.
    fn crash_reports(&self) -> Option<crate::CrashReports> {
        None
    }

    /// The player's answer (the PC persists it; `Allow` sends the reports
    /// waiting and later ones). A no-op where there are no reports.
    fn set_crash_consent(&mut self, _consent: crate::CrashConsent) {}

    /// The tool that started this run, when there is one ([`crate::play_link`],
    /// ADR 0100): the scene open in the editor and where to start in it, the
    /// files that change on disk meanwhile, the editor's Pause and Step. The PC
    /// has it in a development run; `None` in a package, while a recording is
    /// made or played, in online play, on the consoles and the Web (the
    /// default). A game that never asks runs as it always did.
    fn play_link(&mut self) -> Option<&mut dyn crate::PlayLink> {
        None
    }

    /// The memory this hardware has and what holds it ([`crate::MemoryReport`]):
    /// heap used/peak/total and the resident assets by category. Zeros where
    /// the backend doesn't count.
    fn memory(&self) -> crate::MemoryReport {
        crate::MemoryReport::default()
    }
}
