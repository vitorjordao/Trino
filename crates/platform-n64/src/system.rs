//! N64 platform services ([`trino_core::Platform`]): clock, ISViewer log,
//! DFS blobs and cartridge-EEPROM saves (two slots, compressed, written
//! body-first and header-last by `trino_core::save`, so a power cut keeps
//! the previous save; `save_begin`/`save_step` spread the ~7.5 ms-per-block
//! writes over frames instead of freezing).

use alloc::collections::BTreeMap;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::Cell;

use alloc::boxed::Box;
use trino_core::save::{self, Lz, Medium, SLOT_HEADER, WritePlan};
use trino_core::{BlobId, GroupHolder, GroupId, LoadState, MemoryReport, Platform, SaveError};

use crate::{ffi, runtime};

pub struct N64Platform {
    /// Loaded at boot and never freed: `'static` (see `Platform::blob`).
    blobs: BTreeMap<u32, &'static [u8]>,
    /// The hardware tick counter is 32-bit µs (wraps every ~71 min);
    /// widen it to the trait's u64 by tracking wraps.
    last_us: Cell<u32>,
    high: Cell<u64>,
    /// A save being written over frames (`save_begin`).
    pending: Option<Box<Pending>>,
    /// What the last save read found (`Platform::save_status`).
    save_status: trino_core::SaveStatus,
    lz: Option<Box<Lz>>,
    /// Detected at boot (`runtime::hw_tier`).
    tier: trino_core::HwTier,
    /// The asset groups and their loader's state (issue #56,
    /// `N64Assets::pump`).
    pub(crate) groups: crate::assets::Groups,
    /// Accessibility settings, for the session (`Platform::access`).
    access: trino_core::HostedAccess,
    /// Achievements and stats for the session (issue #61): the game's save
    /// holds them (`AchievementState::pack_for`, `restore_achievements`).
    services: trino_core::HostedServices,
    /// The four controller ports as players (issue #67), published by the
    /// host before each update.
    pub players: trino_core::HostedPlayers,
    /// What each port's Rumble Pak was asked to play (Bongo-Kart #180) and
    /// the duty cycle that plays it: the motor is on or off, so a strength
    /// is the share of frames it runs ([`tick`](Self::tick)).
    rumble: trino_core::HostedRumble,
    rumble_duty: [trino_core::DutyCycle; 4],
    rumble_on: u8,
    /// The last clock read: when, and the clock from it (`None`: no RTC).
    rtc: Cell<Option<(u64, Option<trino_core::PinnedClock>)>>,
}

/// An unfinished save: the planned body, how much of it is on the EEPROM,
/// and whether the header (written last) is.
struct Pending {
    plan: WritePlan,
    body: Vec<u8>,
    written: usize,
}

/// The cartridge EEPROM as a [`Medium`]. Every access reaches libdragon as
/// whole 8-byte blocks from a block's start: its `eeprom_read_bytes` /
/// `eeprom_write_bytes` underflow `bytes_left` on a span that starts and
/// ends inside one block (issue #68's `save recovery` step hung in ares on
/// `read(21, 1)`; the write would rewrite the EEPROM from memory past the
/// source), so the rest is a read-modify-write here.
struct Eeprom(usize);

impl Eeprom {
    /// The blocks `at..at + len` touches: (first byte, bytes).
    fn span(at: usize, len: usize) -> (usize, usize) {
        let start = at / BLOCK * BLOCK;
        (start, (at + len).div_ceil(BLOCK) * BLOCK - start)
    }
}

impl Medium for Eeprom {
    fn size(&self) -> usize {
        self.0
    }
    fn read(&mut self, at: usize, buf: &mut [u8]) {
        if buf.is_empty() {
            return;
        }
        let (start, len) = Self::span(at, buf.len());
        if start == at && len == buf.len() {
            unsafe { ffi::trino_save_read(buf.as_mut_ptr(), at as u32, len as u32) };
            return;
        }
        let mut blocks = vec![0u8; len];
        unsafe { ffi::trino_save_read(blocks.as_mut_ptr(), start as u32, len as u32) };
        buf.copy_from_slice(&blocks[at - start..at - start + buf.len()]);
    }
    fn write(&mut self, at: usize, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let (start, len) = Self::span(at, data.len());
        if start == at && len == data.len() {
            unsafe { ffi::trino_save_write(data.as_ptr(), at as u32, len as u32) };
            return;
        }
        let mut blocks = vec![0u8; len];
        unsafe { ffi::trino_save_read(blocks.as_mut_ptr(), start as u32, len as u32) };
        blocks[at - start..at - start + data.len()].copy_from_slice(data);
        unsafe { ffi::trino_save_write(blocks.as_ptr(), start as u32, len as u32) };
    }
}

/// EEPROM block size: the unit `save_step` writes.
const BLOCK: usize = 8;

impl N64Platform {
    pub fn new() -> Self {
        N64Platform {
            blobs: BTreeMap::new(),
            last_us: Cell::new(runtime::now_us()),
            high: Cell::new(0),
            pending: None,
            lz: None,
            save_status: trino_core::SaveStatus::Unknown,
            tier: runtime::hw_tier(),
            groups: crate::assets::Groups::new(),
            access: trino_core::HostedAccess::new(),
            services: trino_core::HostedServices::new(trino_core::ServiceBackend::Session),
            players: trino_core::HostedPlayers::new(),
            rumble: trino_core::HostedRumble::new(),
            rumble_duty: [trino_core::DutyCycle::new(); 4],
            rumble_on: 0,
            rtc: Cell::new(None),
        }
    }

    /// Once a frame (the hosts call it after the game's update): each Rumble
    /// Pak's motor on or off by its strength's duty cycle (1.0 runs every
    /// frame, 0.5 every other one).
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    pub fn tick(&mut self) {
        let now = self.now_micros();
        let _ = self.rumble.take_sent();
        for port in 0..4u8 {
            let strength = self.rumble.state(port, now).strongest();
            let on = self.rumble_duty[port as usize].step(strength);
            let bit = 1u8 << port;
            if on != (self.rumble_on & bit != 0) {
                self.rumble_on ^= bit;
                // SAFETY: shim call, plain integers.
                unsafe { ffi::trino_rumble_set(port as u32, on as u32) };
            }
        }
    }

    /// Note the heap's use for [`Platform::memory`]'s peak (the hosts call
    /// it at every frame's end).
    pub fn sample_heap(&mut self) {
        self.groups.sample();
    }

    fn plan(&mut self, data: &[u8]) -> Result<Box<Pending>, SaveError> {
        let total = self.eeprom_bytes();
        if total < 2 * SLOT_HEADER {
            return Err(SaveError::Unsupported);
        }
        let lz = self.lz.get_or_insert_with(Box::default);
        let mut body = vec![0u8; total];
        let mut scratch = vec![0u8; total];
        let plan = save::plan_write(&mut Eeprom(total), data, &mut body, &mut scratch, lz)?;
        Ok(Box::new(Pending {
            plan,
            body,
            written: 0,
        }))
    }

    /// Write the next block of `p` (body blocks, then the header's two).
    /// True when the header is on the EEPROM.
    fn write_block(p: &mut Pending, total: usize) -> bool {
        let mut e = Eeprom(total);
        let body = p.plan.body_len;
        if p.written < body {
            let n = BLOCK.min(body - p.written);
            let at = p.plan.offset + SLOT_HEADER + p.written;
            e.write(at, &p.body[p.written..p.written + n]);
            p.written += n;
            return false;
        }
        let h = p.written - body;
        if h < SLOT_HEADER {
            e.write(p.plan.offset + h, &p.plan.header[h..h + BLOCK]);
            p.written += BLOCK;
        }
        p.written >= body + SLOT_HEADER
    }

    pub(crate) fn insert_blob(&mut self, id: u32, bytes: Vec<u8>) {
        self.blobs
            .insert(id, alloc::boxed::Box::leak(bytes.into_boxed_slice()));
    }

    fn eeprom_bytes(&self) -> usize {
        unsafe { ffi::trino_save_capacity() as usize }
    }
}

impl Default for N64Platform {
    fn default() -> Self {
        Self::new()
    }
}

impl Platform for N64Platform {
    fn now_micros(&self) -> u64 {
        let now = runtime::now_us();
        if now < self.last_us.get() {
            self.high.set(self.high.get() + (1u64 << 32));
        }
        self.last_us.set(now);
        self.high.get() | now as u64
    }

    /// The cartridge clock, read at most once a second (a Joybus command
    /// blocks the CPU); between reads it runs on the tick counter.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))]
    fn unix_seconds(&self) -> Option<u64> {
        let now = self.now_micros();
        if let Some((at, clock)) = self.rtc.get()
            && now.saturating_sub(at) < 1_000_000
        {
            return clock.map(|c| c.read(now));
        }
        let mut t = [0u8; 6];
        // SAFETY: the shim writes six bytes.
        let clock = if unsafe { ffi::trino_rtc_read(t.as_mut_ptr()) } == 0 {
            None
        } else {
            trino_core::clock::unix_from_civil(&trino_core::clock::Civil {
                year: 1900 + t[0] as u16,
                month: t[1],
                day: t[2],
                hour: t[3],
                min: t[4],
                sec: t[5],
                weekday: 0,
            })
        };
        let clock = clock.map(|secs| trino_core::PinnedClock::new(secs, now));
        self.rtc.set(Some((now, clock)));
        clock.map(|c| c.read(now))
    }

    fn rumble(&mut self, player: u8, low: f32, high: f32, ms: u32) {
        let scale = self.access.get().rumble_factor();
        let now = self.now_micros();
        self.rumble.request(player, low, high, ms, now, scale);
    }

    fn rumble_state(&self, player: u8) -> trino_core::Rumble {
        self.rumble.state(player, self.now_micros())
    }

    fn rumble_support(&self, player: u8) -> trino_core::RumbleSupport {
        if player >= 4 {
            return trino_core::RumbleSupport::Unsupported;
        }
        // SAFETY: shim call, plain integer.
        match unsafe { ffi::trino_rumble_supported(player as u32) } {
            0 => trino_core::RumbleSupport::Disconnected,
            _ => trino_core::RumbleSupport::Ready,
        }
    }

    fn log(&self, message: &str) {
        runtime::log(message);
    }

    fn blob(&self, id: BlobId) -> Option<&'static [u8]> {
        self.blobs.get(&id.0).copied()
    }

    fn load_group(&mut self, group: GroupId) -> LoadState {
        self.groups.table.request_load(group)
    }

    fn unload_group(&mut self, group: GroupId) {
        self.groups.table.request_unload(group);
    }

    fn load_group_for(&mut self, group: GroupId, by: GroupHolder) -> LoadState {
        self.groups.table.request_hold(group, by)
    }

    fn unload_group_for(&mut self, group: GroupId, by: GroupHolder) {
        self.groups.table.release(group, by);
    }

    fn group_state(&self, group: GroupId) -> LoadState {
        self.groups.table.state(group)
    }

    fn group_blob(&self, id: BlobId) -> Option<&[u8]> {
        match self.groups.blobs.get(&id.0) {
            Some(b) => Some(b),
            None => self.blob(id),
        }
    }

    fn memory(&self) -> MemoryReport {
        let ram = crate::hw::caps_of_memory(runtime::memory_size()).ram_bytes;
        self.groups.report(ram)
    }

    fn hw_tier(&self) -> trino_core::HwTier {
        self.tier
    }

    fn trace_platform(&self) -> trino_core::trace::TracePlatform {
        trino_core::trace::TracePlatform::N64
    }

    /// The player's accessibility settings for this session (issue #60):
    /// RAM only; a game keeps them across power cycles by storing
    /// `AccessSettings::pack` in its own save.
    fn access(&self) -> trino_core::AccessSettings {
        self.access.get()
    }

    fn set_access(&mut self, settings: trino_core::AccessSettings) {
        self.access.set(settings);
    }

    fn services(&self) -> Option<&trino_core::HostedServices> {
        Some(&self.services)
    }

    fn services_mut(&mut self) -> Option<&mut trino_core::HostedServices> {
        Some(&mut self.services)
    }

    fn hosted_players(&self) -> Option<&trino_core::HostedPlayers> {
        Some(&self.players)
    }

    fn hosted_players_mut(&mut self) -> Option<&mut trino_core::HostedPlayers> {
        Some(&mut self.players)
    }

    /// The N64 has no language setting (issue #59): `None`, so the game
    /// starts in its default language, then the player's saved choice.
    fn system_language(&self) -> Option<trino_core::LangTag> {
        None
    }

    /// The N64's fixed preset (issue #55): `Low` on both tiers, nothing
    /// scaled. `set_quality` stays the trait's no-op.
    fn quality(&self) -> trino_core::QualitySettings {
        trino_core::QualitySettings::fixed(trino_core::QualityPreset::Low)
    }

    // Host services (issue #200, ADR 0060) keep the trait's documented
    // defaults on the N64: `display_density` is 1 (one fixed screen),
    // `can_quit` and `can_open_url` are false, `request_quit` does nothing
    // (no operating system to return to) and `open_url` answers `Unsupported`.

    fn save_capacity(&self) -> usize {
        save::capacity(self.eeprom_bytes())
    }

    fn save_read(&mut self, buf: &mut [u8]) -> Result<usize, SaveError> {
        let total = self.eeprom_bytes();
        if total < 2 * SLOT_HEADER {
            return Err(SaveError::Unsupported);
        }
        let mut scratch = vec![0u8; total];
        // Blank, foreign or torn both ways: 0 = no save yet.
        let (n, status) = save::read_newest_status(&mut Eeprom(total), buf, &mut scratch);
        self.save_status = status;
        Ok(n)
    }

    fn save_status(&self) -> trino_core::SaveStatus {
        self.save_status
    }

    /// The EEPROM's A/B slots damaged in place (`save::medium_fault`); an
    /// unfinished `save_begin` is dropped first (the power cut it models).
    fn save_fault(&mut self, fault: trino_core::SaveFault) -> Result<(), SaveError> {
        let total = self.eeprom_bytes();
        if total < 2 * SLOT_HEADER {
            return Err(SaveError::Unsupported);
        }
        self.pending = None;
        let mut scratch = vec![0u8; total];
        match save::medium_fault(&mut Eeprom(total), fault, &mut scratch) {
            true => Ok(()),
            false => Err(SaveError::Io),
        }
    }

    fn save_write(&mut self, data: &[u8]) -> Result<(), SaveError> {
        self.pending = None;
        let total = self.eeprom_bytes();
        let mut p = self.plan(data)?;
        while !Self::write_block(&mut p, total) {}
        Ok(())
    }

    fn save_begin(&mut self, data: &[u8]) -> Result<(), SaveError> {
        // An unfinished save never got its header: dropping it is safe.
        self.pending = Some(self.plan(data)?);
        Ok(())
    }

    /// One EEPROM block per call, whatever the budget: libdragon's
    /// `eeprom_write` returns at once and the *next* write waits out the
    /// chip's write cycle (~7.5 ms in ares, up to 15 ms on hardware), so a
    /// second block in the same frame costs that whole wait. A frame later
    /// the cycle is over and a block costs one joybus transaction.
    fn save_step(&mut self, _budget_us: u32) -> Result<bool, SaveError> {
        let total = self.eeprom_bytes();
        let Some(p) = self.pending.as_mut() else {
            return Ok(true);
        };
        if Self::write_block(p, total) {
            self.pending = None;
            return Ok(true);
        }
        Ok(false)
    }
}
