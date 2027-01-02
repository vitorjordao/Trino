//! Input recording and replay (issue #67, ADR 0036): a session as the
//! players' input per frame, so any target can play it again and say
//! where it stopped matching.
//!
//! Trino's sim is deterministic: the same state and the same input give the
//! same next state on the PC, the N64, the 3DS and the Web. A recording
//! (`TREC`) is therefore only the input: per frame the frame's `dt` (raw
//! `f32` bits — the PC's is wall-clock), every local player's
//! [`InputState`] (raw bits, delta-coded against the previous frame: an
//! idle frame is one byte) and, every [`Header::hash_every`] frames, the
//! game's [`state hash`](crate::Game::state_hash) after that frame. A replay
//! feeds the same input to a fresh game and compares the hashes: the first
//! one that differs names the frame the run diverged on (`replay: diverged
//! at frame 1234`).
//!
//! - [`Recorder`]: writes a recording through a [`Sink`] (a `Vec` on the
//!   PC, the debug channel on the consoles), no allocation.
//! - [`Reader`]: decodes one, frame by frame ([`Frame`]).
//! - [`Replay`]: drives a [`Game`](crate::Game) with a recording and checks
//!   its hashes ([`Replay::step`]); the hosts' `TRINO_REPLAY`, the
//!   self-test's `replay` step and the editor's scrubber use it.
//! - [`StateHasher`]: FNV-1a 64 with fixed-width little-endian integers, the
//!   same on every CPU (the N64 is big-endian, `usize` is 32 bits on the
//!   consoles).
//!
//! A recording replays from the state its game started in: the header's
//! [`Header::start_hash`] is the hash before the first frame, and a replay
//! that starts elsewhere reports `diverged at frame 0`.
//!
//! **Snapshots (issue #117, `TREC` v2).** A recording may start mid-game:
//! [`Recorder::begin_from`] stores the game's [`save_state`](crate::Game::save_state)
//! after the header ([`FLAG_SNAPSHOT`], [`Header::start_frame`] the session
//! frame it was taken on), and a replay loads it first
//! ([`Replay::restore`], [`Session::restore`]) and holds the loaded state to
//! the start hash. The PC's crash tail (`crash-*.trec`) is one, so it
//! replays to the crash; `TRINO_RECORD_FROM` and `cargo xtask replay cut`
//! make others. A snapshot is the game's own bytes, so it replays on the
//! build and target that wrote it (the start hash says when it doesn't:
//! `diverged at frame 0`). A recording without one is written as v1, byte
//! for byte as before.
//!
//! Format (`TREC` v1, little-endian; v2 adds the snapshot after it):
//!
//! | Bytes | Field |
//! |---|---|
//! | 4 | `TREC` |
//! | 2 | version (1) |
//! | 2 | flags (bit 0: the frame count is final) |
//! | 4 | game id ([`crate::asset_id`] of its name) |
//! | 2 + 2 | the screen the game was created with |
//! | 1 | players per frame (1..=4) |
//! | 1 | reserved (0) |
//! | 2 | hash every N frames (0: none) |
//! | 4 | start frame (0: from boot) |
//! | 4 | frame count (0 with flag 0: read to the end) |
//! | 8 | start hash (0: none) |
//! | (v2) 4 + n | the snapshot's length, then its bytes |
//!
//! Then one record per frame: a head byte (bit 0 `dt` follows, bit 1 a hash
//! follows, bit 2 the connected mask follows, bits 4..7 which players
//! changed), then `dt` (4), the mask (1), per changed player a 16-bit field
//! mask and the changed fields' raw bits, and the hash (8). Each field of a
//! player: buttons (4), stick (8), right stick (8), triggers (8), pointer
//! (1 tag, 8 if present, 1 screen), pointer buttons (1; bit 7 = the press
//! was cancelled), wheel (4), keys
//! (16), pad (1), touches (1 byte: the count in bits 0..2, bit 7 = the
//! pointer is a finger's; then per finger id (4), position (8), phase (1),
//! screen (1); issue #199). A field bit a recording never needed is never
//! written, so a recording without touches has the bytes it always had. A
//! build that doesn't know the bit stops at that frame as at a corrupt one:
//! its [`Session`] ends the replay there, with a verdict over fewer frames.

use crate::input::{InputState, KeySet};
use crate::math::Vec2;
use crate::players::{MAX_PLAYERS, PlayersInput};
use crate::touch::{MAX_TOUCHES, PointerSource, TOUCH_CAPACITY, Touch, TouchPhase};

/// `TREC`.
pub const MAGIC: [u8; 4] = *b"TREC";
/// The format version of a recording that starts from boot (this build
/// writes it whenever there is no snapshot, and reads it).
pub const VERSION: u16 = 1;
/// The version of a recording that starts from a snapshot (issue #117).
pub const VERSION_SNAPSHOT: u16 = 2;
/// Bytes of the header (a snapshot follows it in v2).
pub const HEADER_LEN: usize = 36;

/// Header flag: the frame count is final (the recording was finished).
pub const FLAG_FINISHED: u16 = 1;
/// Header flag: a snapshot of the game follows the header (v2 only).
pub const FLAG_SNAPSHOT: u16 = 2;
/// The largest snapshot a reader accepts (a hostile file can't make a
/// replay copy more).
pub const MAX_SNAPSHOT: usize = 16 << 20;

/// The recording's header.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Header {
    pub version: u16,
    pub flags: u16,
    /// [`crate::asset_id`] of the game's name (`castle64`, `solid-eleven`):
    /// a replay refuses another game's recording.
    pub game: u32,
    /// The screen the game was created with (its sim may lay out by it).
    pub screen: (u16, u16),
    /// Players per frame (1..=[`MAX_PLAYERS`]).
    pub players: u8,
    /// A hash every this many frames (0: no hashes).
    pub hash_every: u16,
    /// The session frame the first recorded frame was (0: from boot).
    pub start_frame: u32,
    /// Frames recorded (0 with no [`FLAG_FINISHED`]: read to the end).
    pub frames: u32,
    /// The game's state hash before the first frame (0: none).
    pub start_hash: u64,
}

impl Header {
    /// A header for `game` (its name) at `screen`, recording `players`
    /// players, a hash every `hash_every` frames.
    pub fn new(game: &str, screen: (u16, u16), players: u8, hash_every: u16) -> Header {
        Header {
            version: VERSION,
            flags: 0,
            game: crate::asset_id(game),
            screen,
            players: players.clamp(1, MAX_PLAYERS as u8),
            hash_every,
            start_frame: 0,
            frames: 0,
            start_hash: 0,
        }
    }

    pub fn to_bytes(&self) -> [u8; HEADER_LEN] {
        let mut b = [0u8; HEADER_LEN];
        b[0..4].copy_from_slice(&MAGIC);
        b[4..6].copy_from_slice(&self.version.to_le_bytes());
        b[6..8].copy_from_slice(&self.flags.to_le_bytes());
        b[8..12].copy_from_slice(&self.game.to_le_bytes());
        b[12..14].copy_from_slice(&self.screen.0.to_le_bytes());
        b[14..16].copy_from_slice(&self.screen.1.to_le_bytes());
        b[16] = self.players;
        b[18..20].copy_from_slice(&self.hash_every.to_le_bytes());
        b[20..24].copy_from_slice(&self.start_frame.to_le_bytes());
        b[24..28].copy_from_slice(&self.frames.to_le_bytes());
        b[28..36].copy_from_slice(&self.start_hash.to_le_bytes());
        b
    }

    pub fn parse(bytes: &[u8]) -> Result<Header, ReplayError> {
        if bytes.len() < HEADER_LEN {
            return Err(ReplayError::Truncated);
        }
        if bytes[0..4] != MAGIC {
            return Err(ReplayError::NotARecording);
        }
        let u16_at = |i: usize| u16::from_le_bytes([bytes[i], bytes[i + 1]]);
        let u32_at =
            |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
        let version = u16_at(4);
        if version != VERSION && version != VERSION_SNAPSHOT {
            return Err(ReplayError::Version(version));
        }
        // A v2 recording has a snapshot, a v1 never.
        if (u16_at(6) & FLAG_SNAPSHOT != 0) != (version == VERSION_SNAPSHOT) {
            return Err(ReplayError::Corrupt);
        }
        let players = bytes[16];
        if players == 0 || players as usize > MAX_PLAYERS {
            return Err(ReplayError::Corrupt);
        }
        let mut h8 = [0u8; 8];
        h8.copy_from_slice(&bytes[28..36]);
        Ok(Header {
            version,
            flags: u16_at(6),
            game: u32_at(8),
            screen: (u16_at(12), u16_at(14)),
            players,
            hash_every: u16_at(18),
            start_frame: u32_at(20),
            frames: u32_at(24),
            start_hash: u64::from_le_bytes(h8),
        })
    }

    /// Is the frame count final?
    pub fn finished(&self) -> bool {
        self.flags & FLAG_FINISHED != 0
    }

    /// Does a snapshot follow the header (a mid-game start)?
    pub fn has_snapshot(&self) -> bool {
        self.flags & FLAG_SNAPSHOT != 0
    }
}

/// A recording's snapshot (v2) and where its frames start.
fn snapshot_of(
    header: &Header,
    bytes: &[u8],
) -> Result<(Option<(usize, usize)>, usize), ReplayError> {
    if !header.has_snapshot() {
        return Ok((None, HEADER_LEN));
    }
    let len = bytes
        .get(HEADER_LEN..HEADER_LEN + 4)
        .ok_or(ReplayError::Truncated)?;
    let len = u32::from_le_bytes([len[0], len[1], len[2], len[3]]) as usize;
    if len > MAX_SNAPSHOT {
        return Err(ReplayError::Corrupt);
    }
    let start = HEADER_LEN + 4;
    if bytes.len() < start + len {
        return Err(ReplayError::Truncated);
    }
    Ok((Some((start, len)), start + len))
}

/// Why a recording can't be read or replayed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReplayError {
    NotARecording,
    Version(u16),
    /// Shorter than its header or than a frame it starts.
    Truncated,
    /// A field the format doesn't have.
    Corrupt,
    /// Another game's recording.
    WrongGame,
    /// The recording has fingers and this target stores none (the N64):
    /// replaying it would give the game less than the players did.
    NoTouches,
}

impl ReplayError {
    pub fn message(&self) -> &'static str {
        match self {
            ReplayError::NotARecording => "not a TREC recording",
            ReplayError::Version(_) => "a TREC version this build doesn't read",
            ReplayError::Truncated => "the recording ends inside a frame",
            ReplayError::Corrupt => "the recording is corrupt",
            ReplayError::WrongGame => "the recording is another game's",
            ReplayError::NoTouches => "the recording has touches, which this target doesn't store",
        }
    }
}

/// Where a [`Recorder`] writes: anything that takes bytes (a `Vec`'s
/// `extend_from_slice`, the debug channel, a fixed buffer).
pub trait Sink {
    fn put(&mut self, bytes: &[u8]);
}

impl<F: FnMut(&[u8])> Sink for F {
    fn put(&mut self, bytes: &[u8]) {
        self(bytes)
    }
}

/// A fixed buffer as a [`Sink`] (consoles, tests): bytes past its end are
/// dropped and counted.
pub struct SliceSink<'a> {
    pub buf: &'a mut [u8],
    pub len: usize,
    pub dropped: usize,
}

impl<'a> SliceSink<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self {
        SliceSink {
            buf,
            len: 0,
            dropped: 0,
        }
    }

    pub fn bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }
}

impl Sink for SliceSink<'_> {
    fn put(&mut self, bytes: &[u8]) {
        let room = self.buf.len() - self.len;
        let n = bytes.len().min(room);
        self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
        self.len += n;
        self.dropped += bytes.len() - n;
    }
}

/// A [`Sink`] that sends a recording over a text channel (the consoles'
/// debug log: ISViewer, `svcOutputDebugString`, a flashcart's USB) as
/// `TRINO_REC:<hex>` lines of up to 64 bytes each, through `log`. Call
/// [`end`](Self::end) last: it sends what is buffered and `TRINO_REC_END`.
/// `cargo xtask` reassembles the lines into the file ([`decode_line`]).
pub struct LineSink<F: FnMut(&str)> {
    log: F,
    buf: [u8; 64],
    len: usize,
}

impl<F: FnMut(&str)> LineSink<F> {
    pub fn new(log: F) -> Self {
        LineSink {
            log,
            buf: [0; 64],
            len: 0,
        }
    }

    fn flush(&mut self) {
        if self.len == 0 {
            return;
        }
        const HEX: &[u8; 16] = b"0123456789abcdef";
        use core::fmt::Write as _;
        let mut line = crate::TextBuf::<160>::new();
        let _ = line.write_str("TRINO_REC:");
        for b in &self.buf[..self.len] {
            let _ = line.write_char(HEX[(b >> 4) as usize] as char);
            let _ = line.write_char(HEX[(b & 15) as usize] as char);
        }
        let _ = line.write_char('\n');
        (self.log)(line.as_str());
        self.len = 0;
    }

    /// Send the rest and the end marker.
    pub fn end(mut self) {
        self.flush();
        (self.log)("TRINO_REC_END\n");
    }

    /// Any other line through the same channel (what was buffered first).
    pub fn log(&mut self, line: &str) {
        self.flush();
        (self.log)(line);
    }
}

/// A replay on a console says how far it is this often: a few seconds of play,
/// so that a hang reads as silence and a slow game does not.
pub const PROGRESS_FRAMES: u32 = 60;

/// A [`Session`] over a console's debug channel (the N64's and the 3DS's
/// hosts, issue #67): a replay of bytes the build put in the image
/// (`replay.trec`), its verdict logged; or a recording of the live input
/// streamed as `TRINO_REC:` lines ([`LineSink`]), which `cargo xtask run
/// n64|3ds --record` reassembles.
pub struct ChannelSession<'a, F: FnMut(&str)> {
    session: Session<'a>,
    channel: LineSink<F>,
    platform: &'static str,
}

impl<'a, F: FnMut(&str)> ChannelSession<'a, F> {
    /// Replay `bytes` (any game's: the hashes decide), stopping after
    /// `until` frames when given.
    pub fn replay(
        bytes: &'a [u8],
        until: Option<u32>,
        platform: &'static str,
        log: F,
    ) -> Result<Self, ReplayError> {
        Ok(ChannelSession {
            session: Session::replay_any(bytes, until)?,
            channel: LineSink::new(log),
            platform,
        })
    }

    /// Record `game` (its name, its screen) from now on, a hash every
    /// `hash_every` frames, the start state's hash in the header.
    pub fn record(
        game: &dyn crate::Game,
        name: &str,
        screen: (u16, u16),
        hash_every: u16,
        platform: &'static str,
        log: F,
    ) -> Self {
        let mut header = Header::new(name, screen, MAX_PLAYERS as u8, hash_every);
        header.start_hash = game.state_hash().unwrap_or(0);
        let mut channel = LineSink::new(log);
        let session = Session::record(header, &mut channel);
        ChannelSession {
            session,
            channel,
            platform,
        }
    }

    pub fn is_replay(&self) -> bool {
        self.session.is_replay()
    }

    /// A replay compares the game's start state.
    pub fn start(&mut self, game: &dyn crate::Game) {
        if self.session.is_replay() {
            self.session.start(game);
        }
    }

    pub fn input(&mut self, live: &PlayersInput, dt: f32) -> Option<(PlayersInput, f32)> {
        self.session.input(live, dt)
    }

    pub fn after(&mut self, game: &dyn crate::Game, players: &PlayersInput, dt: f32) {
        if let Some(d) = self.session.after(game, players, dt, &mut self.channel) {
            let mut line = crate::TextBuf::<128>::new();
            let _ = core::fmt::Write::write_fmt(
                &mut line,
                format_args!(
                    "TRINO_REPLAY: first divergence at frame {} (expected {:#018x}, got {:#018x})\n",
                    d.frame, d.expected, d.got
                ),
            );
            self.channel.log(line.as_str());
        }
        let frames = self.session.frames();
        if self.session.is_replay() && frames.is_multiple_of(PROGRESS_FRAMES) {
            let mut line = crate::TextBuf::<48>::new();
            let _ = core::fmt::Write::write_fmt(
                &mut line,
                format_args!("TRINO_PROGRESS: replay frame {frames}\n"),
            );
            self.channel.log(line.as_str());
        }
    }

    pub fn frames(&self) -> u32 {
        self.session.frames()
    }

    /// Did the replay pass (so far)?
    pub fn passed(&self) -> bool {
        self.session
            .replay_state()
            .is_none_or(|r| r.diverged.is_none() && r.refused.is_none())
    }

    /// The verdict line (replay) or the end marker (recording).
    pub fn finish(mut self) {
        if self.session.is_replay() {
            let mut line = crate::TextBuf::<160>::new();
            let _ = self.session.verdict(self.platform, &mut line);
            let _ = core::fmt::Write::write_char(&mut line, '\n');
            self.channel.log(line.as_str());
        } else {
            self.channel.end();
        }
    }
}

impl<F: FnMut(&str)> Sink for LineSink<F> {
    fn put(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            let n = (self.buf.len() - self.len).min(bytes.len());
            self.buf[self.len..self.len + n].copy_from_slice(&bytes[..n]);
            self.len += n;
            bytes = &bytes[n..];
            if self.len == self.buf.len() {
                self.flush();
            }
        }
    }
}

/// The bytes of one [`LineSink`] line (anything before `TRINO_REC:` is
/// ignored: an emulator's prefix). `None` for any other line.
pub fn decode_line(line: &str, out: &mut dyn Sink) -> Option<usize> {
    let hex = line.split_once("TRINO_REC:")?.1.trim();
    let digit = |c: u8| match c {
        b'0'..=b'9' => Some(c - b'0'),
        b'a'..=b'f' => Some(c - b'a' + 10),
        _ => None,
    };
    let b = hex.as_bytes();
    if b.len() % 2 != 0 {
        return None;
    }
    for pair in b.chunks(2) {
        let v = (digit(pair[0])? << 4) | digit(pair[1])?;
        out.put(&[v]);
    }
    Some(b.len() / 2)
}

// Field bits of a changed player.
const F_BUTTONS: u16 = 1 << 0;
const F_STICK: u16 = 1 << 1;
const F_RIGHT: u16 = 1 << 2;
const F_TRIGGERS: u16 = 1 << 3;
const F_POINTER: u16 = 1 << 4;
const F_POINTER_BITS: u16 = 1 << 5;
const F_WHEEL: u16 = 1 << 6;
const F_KEYS: u16 = 1 << 7;
const F_PAD: u16 = 1 << 8;
const F_TOUCHES: u16 = 1 << 9;
const F_ALL: u16 = (1 << 10) - 1;

// Head bits of a frame.
const H_DT: u8 = 1 << 0;
const H_HASH: u8 = 1 << 1;
const H_CONNECTED: u8 = 1 << 2;

fn same_vec(a: Vec2, b: Vec2) -> bool {
    a.x.to_bits() == b.x.to_bits() && a.y.to_bits() == b.y.to_bits()
}

fn same_pointer(a: &InputState, b: &InputState) -> bool {
    match (a.pointer, b.pointer) {
        (None, None) => a.pointer_screen == b.pointer_screen,
        (Some(p), Some(q)) => same_vec(p, q) && a.pointer_screen == b.pointer_screen,
        _ => false,
    }
}

fn same_touches(a: &InputState, b: &InputState) -> bool {
    a.touch_meta() == b.touch_meta()
        && a.touches().iter().zip(b.touches()).all(|(p, q)| {
            p.id == q.id
                && p.phase == q.phase
                && p.screen == q.screen
                && same_vec(p.position, q.position)
        })
}

// A recording's finger count against what the target stores.
fn check_touches(count: usize, capacity: usize) -> Result<(), ReplayError> {
    match count {
        n if n > MAX_TOUCHES => Err(ReplayError::Corrupt),
        n if n > capacity => Err(ReplayError::NoTouches),
        _ => Ok(()),
    }
}

/// The fields of `now` that differ from `prev`, bit for bit.
// Out of line: called per player (the N64 keeps code small).
#[inline(never)]
fn changed_fields(prev: &InputState, now: &InputState) -> u16 {
    let mut f = 0;
    if prev.button_bits() != now.button_bits() {
        f |= F_BUTTONS;
    }
    if !same_vec(prev.stick, now.stick) {
        f |= F_STICK;
    }
    if !same_vec(prev.right_stick, now.right_stick) {
        f |= F_RIGHT;
    }
    if !same_vec(prev.triggers, now.triggers) {
        f |= F_TRIGGERS;
    }
    if !same_pointer(prev, now) {
        f |= F_POINTER;
    }
    if prev.pointer_bits() != now.pointer_bits() {
        f |= F_POINTER_BITS;
    }
    if prev.wheel.to_bits() != now.wheel.to_bits() {
        f |= F_WHEEL;
    }
    if prev.keys != now.keys {
        f |= F_KEYS;
    }
    if prev.pad != now.pad {
        f |= F_PAD;
    }
    // Never set where nothing stores a finger (the N64 writes none).
    if TOUCH_CAPACITY > 0 && !same_touches(prev, now) {
        f |= F_TOUCHES;
    }
    f
}

fn put_vec(sink: &mut dyn Sink, v: Vec2) {
    sink.put(&v.x.to_bits().to_le_bytes());
    sink.put(&v.y.to_bits().to_le_bytes());
}

// Out of line: called per player (the N64 keeps code small).
#[inline(never)]
fn put_fields(sink: &mut dyn Sink, s: &InputState, f: u16) {
    sink.put(&f.to_le_bytes());
    if f & F_BUTTONS != 0 {
        sink.put(&s.button_bits().to_le_bytes());
    }
    if f & F_STICK != 0 {
        put_vec(sink, s.stick);
    }
    if f & F_RIGHT != 0 {
        put_vec(sink, s.right_stick);
    }
    if f & F_TRIGGERS != 0 {
        put_vec(sink, s.triggers);
    }
    if f & F_POINTER != 0 {
        match s.pointer {
            Some(p) => {
                sink.put(&[1]);
                put_vec(sink, p);
            }
            None => sink.put(&[0]),
        }
        sink.put(&[s.pointer_screen]);
    }
    if f & F_POINTER_BITS != 0 {
        sink.put(&[s.pointer_bits()]);
    }
    if f & F_WHEEL != 0 {
        sink.put(&s.wheel.to_bits().to_le_bytes());
    }
    if f & F_KEYS != 0 {
        sink.put(&s.keys.to_bytes());
    }
    if f & F_PAD != 0 {
        sink.put(&[s.pad as u8]);
    }
    if TOUCH_CAPACITY > 0 && f & F_TOUCHES != 0 {
        sink.put(&[s.touch_meta()]);
        for t in s.touches() {
            sink.put(&t.id.to_le_bytes());
            put_vec(sink, t.position);
            sink.put(&[t.phase as u8, t.screen]);
        }
    }
}

/// Writes a recording: [`begin`](Self::begin) puts the header, then one
/// [`frame`](Self::frame) per update. Delta-coded against the previous
/// frame, so it needs no allocation and a few bytes per frame.
#[derive(Clone, Debug)]
pub struct Recorder {
    header: Header,
    prev: PlayersInput,
    prev_dt: u32,
    frames: u32,
    bytes: usize,
}

impl Recorder {
    /// Write `header` (its `frames` as given; patch it with
    /// [`finish_header`](Self::finish_header) when the sink can seek).
    pub fn begin(header: Header, sink: &mut dyn Sink) -> Recorder {
        sink.put(&header.to_bytes());
        Recorder {
            header,
            prev: PlayersInput::NONE,
            // A dt no game uses, so the first frame always writes its own.
            prev_dt: u32::MAX,
            frames: 0,
            bytes: HEADER_LEN,
        }
    }

    /// Start from a snapshot (issue #117): `header` (its `start_frame` the
    /// session frame `state` was taken on, its `start_hash` the game's hash
    /// then) becomes v2 with [`FLAG_SNAPSHOT`], and `state` (the game's
    /// [`save_state`](crate::Game::save_state)) follows it.
    pub fn begin_from(header: Header, state: &[u8], sink: &mut dyn Sink) -> Recorder {
        let header = Header {
            version: VERSION_SNAPSHOT,
            flags: header.flags | FLAG_SNAPSHOT,
            ..header
        };
        let mut rec = Recorder::begin(header, sink);
        sink.put(&(state.len() as u32).to_le_bytes());
        sink.put(state);
        rec.bytes += 4 + state.len();
        rec
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    /// Frames written so far.
    pub fn frames(&self) -> u32 {
        self.frames
    }

    /// Bytes written so far (header included).
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Is a hash due after the next frame?
    pub fn hash_due(&self) -> bool {
        let n = self.header.hash_every as u32;
        n != 0 && (self.frames + 1).is_multiple_of(n)
    }

    /// One frame: what the game was given (`players`, `dt`) and, when
    /// [`hash_due`](Self::hash_due), its state hash after the update.
    pub fn frame(
        &mut self,
        sink: &mut dyn Sink,
        players: &PlayersInput,
        dt: f32,
        hash: Option<u64>,
    ) {
        let mut out = Counted { sink, n: 0 };
        let dt_bits = dt.to_bits();
        let mut head = 0u8;
        if dt_bits != self.prev_dt {
            head |= H_DT;
        }
        if hash.is_some() {
            head |= H_HASH;
        }
        if players.connected != self.prev.connected {
            head |= H_CONNECTED;
        }
        let n = self.header.players as usize;
        let mut fields = [0u16; MAX_PLAYERS];
        for (p, f) in fields.iter_mut().enumerate().take(n) {
            *f = changed_fields(&self.prev.players[p], &players.players[p]);
            if *f != 0 {
                head |= 1 << (4 + p);
            }
        }
        out.put(&[head]);
        if head & H_DT != 0 {
            out.put(&dt_bits.to_le_bytes());
        }
        if head & H_CONNECTED != 0 {
            out.put(&[players.connected]);
        }
        for (p, f) in fields.iter().enumerate().take(n) {
            if *f != 0 {
                put_fields(&mut out, &players.players[p], *f);
            }
        }
        if let Some(h) = hash {
            out.put(&h.to_le_bytes());
        }
        self.bytes += out.n;
        self.prev_dt = dt_bits;
        for p in 0..n {
            self.prev.players[p] = players.players[p];
        }
        self.prev.connected = players.connected;
        self.frames += 1;
    }

    /// The header with the final frame count (write it over the first
    /// [`HEADER_LEN`] bytes).
    pub fn finish_header(&self) -> [u8; HEADER_LEN] {
        Header {
            frames: self.frames,
            flags: self.header.flags | FLAG_FINISHED,
            ..self.header
        }
        .to_bytes()
    }
}

/// A [`Sink`] that counts what passes through.
struct Counted<'a> {
    sink: &'a mut dyn Sink,
    n: usize,
}

impl Sink for Counted<'_> {
    fn put(&mut self, bytes: &[u8]) {
        self.n += bytes.len();
        self.sink.put(bytes);
    }
}

/// One decoded frame.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Frame {
    /// Its index in the recording (0 = the first recorded frame).
    pub index: u32,
    pub dt: f32,
    pub players: PlayersInput,
    /// The game's state hash after this frame, when recorded.
    pub hash: Option<u64>,
}

/// Where a [`Reader`] is, apart from its bytes: a reader can be dropped
/// between frames and resumed ([`Reader::resume`]) when the bytes are only
/// borrowed for a moment (a blob in an asset group, borrowed from the
/// platform the game's update also needs).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Cursor {
    header: Header,
    frames_at: usize,
    at: usize,
    cur: PlayersInput,
    dt: f32,
    index: u32,
}

/// Decodes a recording frame by frame.
#[derive(Clone, Debug)]
pub struct Reader<'a> {
    header: Header,
    bytes: &'a [u8],
    /// Where the first frame starts (after a snapshot).
    frames_at: usize,
    snapshot: Option<(usize, usize)>,
    at: usize,
    cur: PlayersInput,
    dt: f32,
    index: u32,
    /// The fingers this target stores: a test plays the N64, with none.
    #[cfg(test)]
    touch_capacity: usize,
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Result<Reader<'a>, ReplayError> {
        let header = Header::parse(bytes)?;
        let (snapshot, frames_at) = snapshot_of(&header, bytes)?;
        Ok(Reader {
            header,
            bytes,
            frames_at,
            snapshot,
            at: frames_at,
            cur: PlayersInput::NONE,
            dt: 0.0,
            index: 0,
            #[cfg(test)]
            touch_capacity: TOUCH_CAPACITY,
        })
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    /// The game state a mid-game recording starts from (v2).
    pub fn snapshot(&self) -> Option<&'a [u8]> {
        self.snapshot.map(|(at, n)| &self.bytes[at..at + n])
    }

    /// Frames decoded so far.
    pub fn position(&self) -> u32 {
        self.index
    }

    /// Where this reader is (to [`resume`](Self::resume) it later over the
    /// same bytes).
    pub fn cursor(&self) -> Cursor {
        Cursor {
            header: self.header,
            frames_at: self.frames_at,
            at: self.at,
            cur: self.cur,
            dt: self.dt,
            index: self.index,
        }
    }

    /// A reader over `bytes` (the same recording) at `cursor`.
    pub fn resume(bytes: &'a [u8], cursor: Cursor) -> Reader<'a> {
        Reader {
            header: cursor.header,
            bytes,
            frames_at: cursor.frames_at,
            snapshot: snapshot_of(&cursor.header, bytes).ok().and_then(|s| s.0),
            at: cursor.at,
            cur: cursor.cur,
            dt: cursor.dt,
            index: cursor.index,
            #[cfg(test)]
            touch_capacity: TOUCH_CAPACITY,
        }
    }

    /// Back to the first frame.
    pub fn rewind(&mut self) {
        self.at = self.frames_at;
        self.cur = PlayersInput::NONE;
        self.dt = 0.0;
        self.index = 0;
    }

    fn take<const N: usize>(&mut self) -> Result<[u8; N], ReplayError> {
        let b = self
            .bytes
            .get(self.at..self.at + N)
            .ok_or(ReplayError::Truncated)?;
        self.at += N;
        let mut out = [0u8; N];
        out.copy_from_slice(b);
        Ok(out)
    }

    fn vec(&mut self) -> Result<Vec2, ReplayError> {
        let x = f32::from_bits(u32::from_le_bytes(self.take::<4>()?));
        let y = f32::from_bits(u32::from_le_bytes(self.take::<4>()?));
        Ok(Vec2::new(x, y))
    }

    // Out of line: called per player (the N64 keeps code small).
    #[inline(never)]
    fn fields(&mut self, s: &mut InputState) -> Result<(), ReplayError> {
        let f = u16::from_le_bytes(self.take::<2>()?);
        if f & !F_ALL != 0 {
            return Err(ReplayError::Corrupt);
        }
        if f & F_BUTTONS != 0 {
            s.set_button_bits(u32::from_le_bytes(self.take::<4>()?));
        }
        if f & F_STICK != 0 {
            s.stick = self.vec()?;
        }
        if f & F_RIGHT != 0 {
            s.right_stick = self.vec()?;
        }
        if f & F_TRIGGERS != 0 {
            s.triggers = self.vec()?;
        }
        if f & F_POINTER != 0 {
            let [tag] = self.take::<1>()?;
            s.pointer = match tag {
                0 => None,
                1 => Some(self.vec()?),
                _ => return Err(ReplayError::Corrupt),
            };
            s.pointer_screen = self.take::<1>()?[0];
        }
        if f & F_POINTER_BITS != 0 {
            s.set_pointer_bits(self.take::<1>()?[0]);
        }
        if f & F_WHEEL != 0 {
            s.wheel = f32::from_bits(u32::from_le_bytes(self.take::<4>()?));
        }
        if f & F_KEYS != 0 {
            s.keys = KeySet::from_bytes(self.take::<16>()?);
        }
        if f & F_PAD != 0 {
            s.pad = self.take::<1>()?[0] != 0;
        }
        if f & F_TOUCHES != 0 {
            self.touches(s)?;
        }
        Ok(())
    }

    // The fingers' field: the meta byte, then the fingers.
    #[inline(never)]
    fn touches(&mut self, s: &mut InputState) -> Result<(), ReplayError> {
        let [meta] = self.take::<1>()?;
        if meta & 0x78 != 0 {
            return Err(ReplayError::Corrupt);
        }
        let count = (meta & 7) as usize;
        #[cfg(not(test))]
        let capacity = TOUCH_CAPACITY;
        #[cfg(test)]
        let capacity = self.touch_capacity;
        check_touches(count, capacity)?;
        s.clear_touches();
        s.set_pointer_source(if meta & 0x80 != 0 {
            PointerSource::Touch
        } else {
            PointerSource::Mouse
        });
        for _ in 0..count {
            let id = u32::from_le_bytes(self.take::<4>()?);
            let position = self.vec()?;
            let [phase, screen] = self.take::<2>()?;
            let phase = TouchPhase::from_u8(phase).ok_or(ReplayError::Corrupt)?;
            if screen > 1 {
                return Err(ReplayError::Corrupt);
            }
            s.push_touch(Touch {
                id,
                position,
                phase,
                screen,
            });
        }
        Ok(())
    }

    /// The next frame; `None` at the end (the header's count when it is
    /// final, else the end of the bytes).
    pub fn next_frame(&mut self) -> Option<Result<Frame, ReplayError>> {
        if self.header.finished() && self.index >= self.header.frames {
            return None;
        }
        if self.at >= self.bytes.len() {
            return if self.header.finished() {
                Some(Err(ReplayError::Truncated))
            } else {
                None
            };
        }
        Some(self.decode())
    }

    fn decode(&mut self) -> Result<Frame, ReplayError> {
        let [head] = self.take::<1>()?;
        if head & 0b1000 != 0 || (head >> 4) >> self.header.players != 0 {
            return Err(ReplayError::Corrupt);
        }
        if head & H_DT != 0 {
            self.dt = f32::from_bits(u32::from_le_bytes(self.take::<4>()?));
        }
        if head & H_CONNECTED != 0 {
            self.cur.connected = self.take::<1>()?[0];
        }
        for p in 0..self.header.players as usize {
            if head & (1 << (4 + p)) != 0 {
                let mut s = self.cur.players[p];
                self.fields(&mut s)?;
                self.cur.players[p] = s;
            }
        }
        let hash = if head & H_HASH != 0 {
            Some(u64::from_le_bytes(self.take::<8>()?))
        } else {
            None
        };
        let frame = Frame {
            index: self.index,
            dt: self.dt,
            players: self.cur,
            hash,
        };
        self.index += 1;
        Ok(frame)
    }
}

/// How a replayed frame compared with the recording.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Check {
    /// The recording has no hash for this frame.
    Unchecked,
    /// The game's hash equals the recording's.
    Match,
    /// It doesn't: the run diverged on this frame.
    Diverged { expected: u64, got: u64 },
    /// The recording has a hash and the game hashes nothing
    /// ([`Game::state_hash`](crate::Game::state_hash) is `None`).
    NoHash,
}

/// Where a replay first stopped matching.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Divergence {
    /// Frames run when the state first differed: 0 is the start state, 1
    /// the state after the first frame (`diverged at frame 1234`).
    pub frame: u32,
    pub expected: u64,
    pub got: u64,
}

/// Drives a game with a recording: [`start`](Self::start) checks the start
/// state, each [`step`](Self::step) feeds one frame and checks its hash.
#[derive(Clone, Debug)]
pub struct Replay<'a> {
    reader: Reader<'a>,
    /// The first divergence (later frames keep running).
    pub diverged: Option<Divergence>,
    /// Set when the recording needs what this target doesn't store
    /// ([`ReplayError::NoTouches`]): the replay stops there and fails.
    pub refused: Option<ReplayError>,
    /// Hashes compared so far, and the last one the game gave.
    pub checked: u32,
    pub last_hash: Option<u64>,
}

impl<'a> Replay<'a> {
    /// A replay of `bytes` for `game` (its name: [`Header::game`] must
    /// match).
    pub fn new(bytes: &'a [u8], game: &str) -> Result<Replay<'a>, ReplayError> {
        let reader = Reader::new(bytes)?;
        if reader.header().game != crate::asset_id(game) {
            return Err(ReplayError::WrongGame);
        }
        Ok(Replay {
            reader,
            diverged: None,
            refused: None,
            checked: 0,
            last_hash: None,
        })
    }

    /// A replay of `bytes` whatever game recorded it (a console host that
    /// doesn't know its game's name; the hashes still decide).
    pub fn new_any(bytes: &'a [u8]) -> Result<Replay<'a>, ReplayError> {
        Ok(Replay {
            reader: Reader::new(bytes)?,
            diverged: None,
            refused: None,
            checked: 0,
            last_hash: None,
        })
    }

    pub fn header(&self) -> &Header {
        self.reader.header()
    }

    /// Frames fed so far.
    pub fn position(&self) -> u32 {
        self.reader.position()
    }

    /// The snapshot a mid-game recording starts from.
    pub fn snapshot(&self) -> Option<&'a [u8]> {
        self.reader.snapshot()
    }

    /// Load the recording's snapshot into `game` (issue #117; before
    /// [`start`](Self::start)). True when there is none, or the game took
    /// it; false when the game refused it (another build's or target's
    /// state, or a game whose snapshots don't leave their process:
    /// [`Game::portable_state`](crate::Game::portable_state)), and
    /// [`start`](Self::start) will then report the start.
    pub fn restore(&mut self, game: &mut dyn crate::Game) -> bool {
        match self.reader.snapshot() {
            None => true,
            // A game whose snapshots hold addresses never loads one from a
            // file (`Game::portable_state`).
            Some(state) => game.portable_state() && game.load_state(state),
        }
    }

    /// Compare the fresh game's state with the recording's start hash
    /// (nothing to compare when either has none).
    pub fn start(&mut self, game: &dyn crate::Game) -> Check {
        let want = self.reader.header().start_hash;
        match (want, game.state_hash()) {
            (0, _) | (_, None) => Check::Unchecked,
            (expected, Some(got)) if expected == got => Check::Match,
            (expected, Some(got)) => {
                self.diverged.get_or_insert(Divergence {
                    frame: 0,
                    expected,
                    got,
                });
                Check::Diverged { expected, got }
            }
        }
    }

    /// Decode the next frame without running it (`None` at the end).
    pub fn next_frame(&mut self) -> Option<Result<Frame, ReplayError>> {
        let frame = self.reader.next_frame();
        if let Some(Err(ReplayError::NoTouches)) = frame {
            self.refused = Some(ReplayError::NoTouches);
        }
        frame
    }

    /// Compare `game`'s state after `frame` with the recording.
    pub fn check(&mut self, frame: &Frame, game: &dyn crate::Game) -> Check {
        let Some(expected) = frame.hash else {
            return Check::Unchecked;
        };
        let Some(got) = game.state_hash() else {
            return Check::NoHash;
        };
        self.checked += 1;
        self.last_hash = Some(got);
        if got == expected {
            Check::Match
        } else {
            self.diverged.get_or_insert(Divergence {
                frame: frame.index + 1,
                expected,
                got,
            });
            Check::Diverged { expected, got }
        }
    }

    /// One frame: publish its players to `platform` (when it hosts
    /// players), run `game.update_with` with player 0 and the recorded
    /// `dt`, then check the hash. `None` at the end of the recording.
    pub fn step(
        &mut self,
        game: &mut dyn crate::Game,
        platform: &mut dyn crate::Platform,
        audio: &mut dyn crate::Audio,
    ) -> Option<Result<(Frame, Check), ReplayError>> {
        let frame = match self.next_frame()? {
            Ok(f) => f,
            Err(e) => return Some(Err(e)),
        };
        if let Some(h) = platform.hosted_players_mut() {
            h.publish_players(&frame.players);
        }
        game.update_with(platform, &frame.players.players[0], audio, frame.dt);
        let check = self.check(&frame, game);
        Some(Ok((frame, check)))
    }
}

/// One run's input as a host drives it: live, recorded or replayed. The
/// PC's and the Web's hosts wrap it (files, `localStorage`, the console
/// lines); each frame they ask [`input`](Self::input) what to feed the
/// update, then hand the game to [`after`](Self::after).
#[derive(Clone, Debug)]
pub struct Session<'a> {
    mode: SessionMode<'a>,
}

// A session is one per host, never in a hot array: the variants' sizes
// don't matter (and boxing needs `alloc`, which the core hasn't).
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug)]
enum SessionMode<'a> {
    Live,
    Record {
        rec: Recorder,
        hashes: u32,
    },
    Replay {
        replay: Replay<'a>,
        until: Option<u32>,
        pending: Option<Frame>,
        ended: bool,
    },
}

impl<'a> Session<'a> {
    /// Live input, nothing recorded.
    pub const fn live() -> Session<'a> {
        Session {
            mode: SessionMode::Live,
        }
    }

    /// Record into `sink` (the header goes there now; write
    /// [`start`](Self::start)'s and [`finish_header`](Self::finish_header)'s
    /// headers over its first [`HEADER_LEN`] bytes when the sink can).
    pub fn record(header: Header, sink: &mut dyn Sink) -> Session<'a> {
        Session {
            mode: SessionMode::Record {
                rec: Recorder::begin(header, sink),
                hashes: 0,
            },
        }
    }

    /// Record into `sink` from a snapshot of the game (issue #117,
    /// [`Recorder::begin_from`]): `header`'s `start_frame` and `start_hash`
    /// say where and what it was.
    pub fn record_from(header: Header, state: &[u8], sink: &mut dyn Sink) -> Session<'a> {
        Session {
            mode: SessionMode::Record {
                rec: Recorder::begin_from(header, state, sink),
                hashes: 0,
            },
        }
    }

    /// Replay `bytes`, a recording of `game`, stopping after `until`
    /// frames when given.
    pub fn replay(
        bytes: &'a [u8],
        game: &str,
        until: Option<u32>,
    ) -> Result<Session<'a>, ReplayError> {
        Ok(Session {
            mode: SessionMode::Replay {
                replay: Replay::new(bytes, game)?,
                until,
                pending: None,
                ended: false,
            },
        })
    }

    /// [`replay`](Self::replay) without the game check ([`Replay::new_any`]).
    pub fn replay_any(bytes: &'a [u8], until: Option<u32>) -> Result<Session<'a>, ReplayError> {
        Ok(Session {
            mode: SessionMode::Replay {
                replay: Replay::new_any(bytes)?,
                until,
                pending: None,
                ended: false,
            },
        })
    }

    pub fn is_replay(&self) -> bool {
        matches!(self.mode, SessionMode::Replay { .. })
    }

    pub fn is_recording(&self) -> bool {
        matches!(self.mode, SessionMode::Record { .. })
    }

    /// A replay of a mid-game recording loads its snapshot into `game`
    /// ([`Replay::restore`]); call it before [`start`](Self::start). True
    /// for anything else.
    pub fn restore(&mut self, game: &mut dyn crate::Game) -> bool {
        match &mut self.mode {
            SessionMode::Replay { replay, .. } => replay.restore(game),
            _ => true,
        }
    }

    /// The game before its first frame. Recording: the header with its
    /// start hash (write it over the sink's first bytes). Replay: the start
    /// state is compared (a different start is `diverged at frame 0`).
    pub fn start(&mut self, game: &dyn crate::Game) -> Option<[u8; HEADER_LEN]> {
        match &mut self.mode {
            SessionMode::Live => None,
            SessionMode::Record { rec, .. } if rec.header.has_snapshot() => {
                // The snapshot's hash, set when it was taken.
                Some(rec.header.to_bytes())
            }
            SessionMode::Record { rec, .. } => {
                rec.header.start_hash = game.state_hash().unwrap_or(0);
                Some(rec.header.to_bytes())
            }
            SessionMode::Replay { replay, .. } => {
                replay.start(game);
                None
            }
        }
    }

    /// The input to feed this frame: `live` and `dt` (live, recording), or
    /// the recording's (replay; `None` once it ended or reached `until`,
    /// or on a broken frame).
    pub fn input(&mut self, live: &PlayersInput, dt: f32) -> Option<(PlayersInput, f32)> {
        match &mut self.mode {
            SessionMode::Live | SessionMode::Record { .. } => Some((*live, dt)),
            SessionMode::Replay {
                replay,
                until,
                pending,
                ended,
            } => {
                if *ended || until.is_some_and(|u| replay.position() >= u) {
                    *ended = true;
                    return None;
                }
                match replay.next_frame() {
                    Some(Ok(f)) => {
                        *pending = Some(f);
                        Some((f.players, f.dt))
                    }
                    _ => {
                        *ended = true;
                        None
                    }
                }
            }
        }
    }

    /// After the update with `players` and `dt`: record the frame into
    /// `sink` (with the game's hash when due), or check the replayed one.
    /// Returns the replay's first divergence when this frame found it.
    pub fn after(
        &mut self,
        game: &dyn crate::Game,
        players: &PlayersInput,
        dt: f32,
        sink: &mut dyn Sink,
    ) -> Option<Divergence> {
        match &mut self.mode {
            SessionMode::Live => None,
            SessionMode::Record { rec, hashes } => {
                let hash = if rec.hash_due() {
                    game.state_hash()
                } else {
                    None
                };
                *hashes += hash.is_some() as u32;
                rec.frame(sink, players, dt, hash);
                None
            }
            SessionMode::Replay {
                replay, pending, ..
            } => {
                let f = pending.take()?;
                let first = replay.diverged.is_none();
                match replay.check(&f, game) {
                    Check::Diverged { .. } if first => replay.diverged,
                    _ => None,
                }
            }
        }
    }

    /// Has the replay run out?
    pub fn ended(&self) -> bool {
        matches!(self.mode, SessionMode::Replay { ended: true, .. })
    }

    /// Frames recorded or replayed so far.
    pub fn frames(&self) -> u32 {
        match &self.mode {
            SessionMode::Live => 0,
            SessionMode::Record { rec, .. } => rec.frames(),
            SessionMode::Replay { replay, .. } => replay.position(),
        }
    }

    /// Hashes recorded (recording) or compared (replay).
    pub fn hashes(&self) -> u32 {
        match &self.mode {
            SessionMode::Live => 0,
            SessionMode::Record { hashes, .. } => *hashes,
            SessionMode::Replay { replay, .. } => replay.checked,
        }
    }

    /// The recording's final header (frame count, finished flag).
    pub fn finish_header(&self) -> Option<[u8; HEADER_LEN]> {
        match &self.mode {
            SessionMode::Record { rec, .. } => Some(rec.finish_header()),
            _ => None,
        }
    }

    /// The replay, for its verdict.
    pub fn replay_state(&self) -> Option<&Replay<'a>> {
        match &self.mode {
            SessionMode::Replay { replay, .. } => Some(replay),
            _ => None,
        }
    }

    /// The replay's verdict line: `TRINO_REPLAY: ok frames=… checked=…
    /// hash=… on <platform>` or `TRINO_REPLAY: diverged at frame … (expected
    /// …, got …) on <platform>` (`cargo xtask replay` reads it).
    pub fn verdict(&self, platform: &str, out: &mut dyn core::fmt::Write) -> core::fmt::Result {
        let Some(replay) = self.replay_state() else {
            return Ok(());
        };
        if let Some(e) = replay.refused {
            return write!(
                out,
                "TRINO_REPLAY: refused at frame {}: {} on {platform}",
                replay.position(),
                e.message()
            );
        }
        match replay.diverged {
            Some(d) => write!(
                out,
                "TRINO_REPLAY: diverged at frame {} (expected {:#018x}, got {:#018x}) on {platform}",
                d.frame, d.expected, d.got
            ),
            None => write!(
                out,
                "TRINO_REPLAY: ok frames={} checked={} hash={:#018x} on {platform}",
                replay.position(),
                replay.checked,
                replay.last_hash.unwrap_or(0)
            ),
        }
    }
}

/// The platform a portable replay runs against (issue #67): the host's
/// clock, log, blobs, asset groups and players, and nothing the player's
/// machine keeps — no save, the default accessibility and quality, no
/// language, no services. A game that reads those while it plays would
/// replay differently wherever they differ (an old save on one SD card);
/// a recording made through `Neutral` replays the same everywhere.
pub struct Neutral<'a>(pub &'a mut dyn crate::Platform);

impl crate::Platform for Neutral<'_> {
    fn now_micros(&self) -> u64 {
        self.0.now_micros()
    }
    fn log(&self, message: &str) {
        self.0.log(message)
    }
    fn blob(&self, id: crate::BlobId) -> Option<&'static [u8]> {
        self.0.blob(id)
    }
    fn group_blob(&self, id: crate::BlobId) -> Option<&[u8]> {
        self.0.group_blob(id)
    }
    fn load_group(&mut self, group: crate::GroupId) -> crate::LoadState {
        self.0.load_group(group)
    }
    fn load_group_first(&mut self, group: crate::GroupId) -> crate::LoadState {
        self.0.load_group_first(group)
    }
    fn unload_group(&mut self, group: crate::GroupId) {
        self.0.unload_group(group)
    }
    fn group_state(&self, group: crate::GroupId) -> crate::LoadState {
        self.0.group_state(group)
    }
    fn hw_tier(&self) -> crate::HwTier {
        self.0.hw_tier()
    }
    fn hosted_players(&self) -> Option<&crate::HostedPlayers> {
        self.0.hosted_players()
    }
    fn hosted_players_mut(&mut self) -> Option<&mut crate::HostedPlayers> {
        self.0.hosted_players_mut()
    }
}

/// FNV-1a 64 over fixed-width little-endian values: a state hash that is the
/// same on every target (the N64 is big-endian, `usize` is 32 bits on the
/// consoles: [`usize`](Self::usize) widens it to 64). Floats go through
/// [`f32`](Self::f32) (their bits).
///
/// It deliberately does not implement `core::hash::Hasher`: `#[derive(Hash)]`
/// hashes an integer array or slice as its raw memory (`Hash::hash_slice`),
/// in the CPU's byte order, so a derived hash of `[u16; 3]` differs between
/// the PC and the N64. Hash each field by hand.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StateHasher(u64);

impl Default for StateHasher {
    fn default() -> Self {
        Self::new()
    }
}

impl StateHasher {
    pub const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    // The write methods stay out of line: a game hashes dozens of fields,
    // and inlined they cost the N64 kilobytes of RDRAM (issue #67).
    pub const fn new() -> StateHasher {
        StateHasher(Self::OFFSET)
    }

    #[inline(never)]
    pub fn bytes(&mut self, bytes: &[u8]) -> &mut Self {
        for b in bytes {
            self.0 ^= *b as u64;
            self.0 = self.0.wrapping_mul(Self::PRIME);
        }
        self
    }

    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.bytes(&[v])
    }

    pub fn bool(&mut self, v: bool) -> &mut Self {
        self.u8(v as u8)
    }

    pub fn u16(&mut self, v: u16) -> &mut Self {
        self.bytes(&v.to_le_bytes())
    }

    #[inline(never)]
    pub fn u32(&mut self, v: u32) -> &mut Self {
        self.bytes(&v.to_le_bytes())
    }

    pub fn i32(&mut self, v: i32) -> &mut Self {
        self.bytes(&v.to_le_bytes())
    }

    #[inline(never)]
    pub fn u64(&mut self, v: u64) -> &mut Self {
        self.bytes(&v.to_le_bytes())
    }

    /// An index or a count, as 64 bits on every target.
    pub fn usize(&mut self, v: usize) -> &mut Self {
        self.u64(v as u64)
    }

    /// A float's bits. With the `strict-determinism` feature a NaN or a
    /// subnormal panics: their bits (NaN payloads) and their arithmetic
    /// (the N64 flushes subnormals) differ between CPUs.
    #[inline(never)]
    pub fn f32(&mut self, v: f32) -> &mut Self {
        crate::determinism::check_f32(v);
        self.u32(v.to_bits())
    }

    pub fn vec2(&mut self, v: Vec2) -> &mut Self {
        self.f32(v.x).f32(v.y)
    }

    pub fn vec3(&mut self, v: crate::Vec3) -> &mut Self {
        self.f32(v.x).f32(v.y).f32(v.z)
    }

    pub const fn value(&self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{Button, Key};

    fn session(frames: u32) -> std::vec::Vec<(PlayersInput, f32)> {
        (0..frames)
            .map(|f| {
                let mut p = PlayersInput::single(InputState::IDLE);
                let s = &mut p.players[0];
                if f % 7 < 3 {
                    s.set(Button::A, true);
                }
                s.stick = Vec2::new((f as f32 * 0.37).sin_approx(), -0.25);
                if f == 5 {
                    s.pointer = Some(Vec2::new(10.5, 20.25));
                    s.pointer_screen = 1;
                    s.set_key(Key::Space, true);
                    s.wheel = 1.5;
                }
                if f >= 10 {
                    p.connected = 0b11;
                    p.players[1].set(Button::B, f % 2 == 0);
                    p.players[1].triggers = Vec2::new(0.5, 1.0);
                    p.players[1].pad = true;
                }
                // The PC's wall-clock dt: a new value most frames.
                let dt = 1.0 / 60.0 + (f % 3) as f32 * 1e-4;
                (p, dt)
            })
            .collect()
    }

    trait SinApprox {
        fn sin_approx(self) -> f32;
    }
    impl SinApprox for f32 {
        fn sin_approx(self) -> f32 {
            crate::math3d::sin(self)
        }
    }

    fn record(s: &[(PlayersInput, f32)], hash_every: u16) -> std::vec::Vec<u8> {
        let mut out = std::vec::Vec::new();
        let header = Header::new("test", (320, 240), 2, hash_every);
        let mut sink = |b: &[u8]| out.extend_from_slice(b);
        let mut rec = Recorder::begin(header, &mut sink);
        for (i, (p, dt)) in s.iter().enumerate() {
            let h = rec.hash_due().then_some(i as u64 * 31);
            rec.frame(&mut sink, p, *dt, h);
        }
        let head = rec.finish_header();
        out[..HEADER_LEN].copy_from_slice(&head);
        out
    }

    #[test]
    fn a_recording_decodes_to_exactly_what_was_recorded() {
        let s = session(40);
        let bytes = record(&s, 4);
        let mut r = Reader::new(&bytes).unwrap();
        assert_eq!(r.header().frames, 40);
        assert!(r.header().finished());
        assert_eq!(r.header().game, crate::asset_id("test"));
        for (i, (p, dt)) in s.iter().enumerate() {
            let f = r.next_frame().unwrap().unwrap();
            assert_eq!(f.index, i as u32);
            assert_eq!(f.dt.to_bits(), dt.to_bits());
            assert_eq!(f.players.connected, p.connected);
            assert_eq!(f.players.players[0], p.players[0], "frame {i}");
            assert_eq!(f.players.players[1], p.players[1], "frame {i}");
            let want = ((i + 1) % 4 == 0).then_some(i as u64 * 31);
            assert_eq!(f.hash, want);
        }
        assert!(r.next_frame().is_none());
        r.rewind();
        assert_eq!(r.next_frame().unwrap().unwrap().index, 0);
        // Dropped and resumed between frames: the same frames.
        let mut cursor = Reader::new(&bytes).unwrap().cursor();
        for (i, (p, _)) in s.iter().enumerate() {
            let mut r = Reader::resume(&bytes, cursor);
            let f = r.next_frame().unwrap().unwrap();
            assert_eq!((f.index, f.players), (i as u32, *p));
            cursor = r.cursor();
        }
    }

    #[test]
    fn a_recording_survives_the_debug_channel() {
        let bytes = record(&session(40), 3);
        let mut lines = std::vec::Vec::new();
        let mut sink = LineSink::new(|l: &str| lines.push(std::string::String::from(l)));
        sink.put(&bytes[..10]);
        sink.put(&bytes[10..]);
        sink.end();
        assert_eq!(lines.last().map(|l| l.as_str()), Some("TRINO_REC_END\n"));
        assert!(lines.iter().all(|l| l.len() <= 10 + 128 + 1));
        let mut back = std::vec::Vec::new();
        for l in &lines {
            // An emulator's prefix in front of the channel's text.
            decode_line(&std::format!("[ares] {l}"), &mut |b: &[u8]| {
                back.extend_from_slice(b)
            });
        }
        assert_eq!(back, bytes);
        assert_eq!(decode_line("TRINO_STEP:x", &mut |_: &[u8]| {}), None);
        assert_eq!(decode_line("TRINO_REC:abc", &mut |_: &[u8]| {}), None);
    }

    #[test]
    fn an_idle_frame_is_one_byte() {
        let idle = (PlayersInput::single(InputState::IDLE), 1.0 / 60.0);
        let bytes = record(&[idle; 100], 0);
        // The first frame writes its dt and the connected mask; the rest
        // are a bare head byte each.
        assert_eq!(bytes.len(), HEADER_LEN + (1 + 4 + 1) + 99);
    }

    #[test]
    fn a_truncated_or_corrupt_recording_is_an_error_not_a_panic() {
        let bytes = record(&session(20), 1);
        for cut in HEADER_LEN..bytes.len() {
            let mut r = Reader::new(&bytes[..cut]).unwrap();
            let mut n = 0;
            while let Some(f) = r.next_frame() {
                if f.is_err() {
                    break;
                }
                n += 1;
            }
            assert!(n < 20, "cut at {cut} still read every frame");
        }
        assert_eq!(Reader::new(b"nope").unwrap_err(), ReplayError::Truncated);
        let mut bad = bytes.clone();
        bad[0] = b'X';
        assert_eq!(Reader::new(&bad).unwrap_err(), ReplayError::NotARecording);
        let mut bad = bytes.clone();
        bad[HEADER_LEN] = 0xff; // a third player in a 2-player recording
        assert_eq!(
            Reader::new(&bad).unwrap().next_frame(),
            Some(Err(ReplayError::Corrupt))
        );
    }

    #[test]
    fn an_unfinished_recording_reads_to_its_end() {
        let s = session(12);
        let mut bytes = record(&s, 0);
        let h = Header::new("test", (320, 240), 2, 0);
        bytes[..HEADER_LEN].copy_from_slice(&h.to_bytes());
        let mut r = Reader::new(&bytes).unwrap();
        let mut n = 0;
        while let Some(f) = r.next_frame() {
            f.unwrap();
            n += 1;
        }
        assert_eq!(n, 12);
    }

    #[test]
    fn the_state_hasher_is_fixed_width_little_endian() {
        // Pinned values: a change here changes every recording's hashes.
        let mut h = StateHasher::new();
        h.u32(0x0102_0304).f32(1.5).usize(7);
        assert_eq!(h.value(), {
            let mut r = StateHasher::new();
            r.bytes(&[4, 3, 2, 1])
                .bytes(&1.5f32.to_bits().to_le_bytes())
                .bytes(&7u64.to_le_bytes());
            r.value()
        });
        // FNV-1a 64's published value for "a".
        assert_eq!(
            StateHasher::new().bytes(b"a").value(),
            0xaf63_dc4c_8601_ec8c
        );
    }

    /// A game whose state is a sum of its inputs.
    struct Summer {
        sum: u64,
        dt: f32,
    }

    impl crate::Game for Summer {
        fn update(&mut self, input: &InputState, _: &mut dyn crate::Audio, dt: f32) {
            self.sum = self
                .sum
                .wrapping_mul(31)
                .wrapping_add(input.button_bits() as u64 + input.stick.x.to_bits() as u64);
            self.dt += dt;
        }
        fn render(&mut self, _: &mut dyn crate::Renderer) {}
        fn state_hash(&self) -> Option<u64> {
            Some(*StateHasher::new().u64(self.sum).f32(self.dt)).map(|h| h.value())
        }
        fn state_size(&self) -> usize {
            12
        }
        fn save_state(&self, out: &mut [u8]) -> Option<usize> {
            out.get_mut(..8)?.copy_from_slice(&self.sum.to_le_bytes());
            out.get_mut(8..12)?.copy_from_slice(&self.dt.to_le_bytes());
            Some(12)
        }
        fn portable_state(&self) -> bool {
            true
        }
        fn load_state(&mut self, b: &[u8]) -> bool {
            if b.len() != 12 {
                return false;
            }
            self.sum = u64::from_le_bytes(b[..8].try_into().unwrap());
            self.dt = f32::from_le_bytes(b[8..12].try_into().unwrap());
            true
        }
    }

    struct Fake {
        hosted: crate::HostedPlayers,
    }
    impl crate::Platform for Fake {
        fn now_micros(&self) -> u64 {
            0
        }
        fn log(&self, _: &str) {}
        fn hosted_players(&self) -> Option<&crate::HostedPlayers> {
            Some(&self.hosted)
        }
        fn hosted_players_mut(&mut self) -> Option<&mut crate::HostedPlayers> {
            Some(&mut self.hosted)
        }
    }
    struct Mute;
    impl crate::Audio for Mute {
        fn play_sound(&mut self, _: crate::SoundId) {}
        fn play_music(&mut self, _: crate::MusicId, _: bool) {}
        fn stop_music(&mut self) {}
        fn set_master_volume(&mut self, _: f32) {}
    }

    fn recorded_game(s: &[(PlayersInput, f32)]) -> std::vec::Vec<u8> {
        let mut out = std::vec::Vec::new();
        let mut g = Summer { sum: 0, dt: 0.0 };
        let mut header = Header::new("summer", (320, 240), 2, 1);
        header.start_hash = crate::Game::state_hash(&g).unwrap();
        let mut sink = |b: &[u8]| out.extend_from_slice(b);
        let mut rec = Recorder::begin(header, &mut sink);
        for (p, dt) in s {
            crate::Game::update(&mut g, &p.players[0], &mut Mute, *dt);
            let h = rec.hash_due().then(|| crate::Game::state_hash(&g).unwrap());
            rec.frame(&mut sink, p, *dt, h);
        }
        let head = rec.finish_header();
        out[..HEADER_LEN].copy_from_slice(&head);
        out
    }

    #[test]
    fn a_replay_matches_its_recording_and_names_the_frame_it_diverges_on() {
        let s = session(30);
        let bytes = recorded_game(&s);
        let mut fake = Fake {
            hosted: crate::HostedPlayers::new(),
        };
        // The same game: every hash matches.
        let mut g = Summer { sum: 0, dt: 0.0 };
        let mut replay = Replay::new(&bytes, "summer").unwrap();
        assert_eq!(replay.start(&g), Check::Match);
        let mut n = 0;
        while let Some(r) = replay.step(&mut g, &mut fake, &mut Mute) {
            let (frame, check) = r.unwrap();
            assert_eq!(check, Check::Match, "frame {}", frame.index);
            assert_eq!(crate::Platform::players(&fake), &frame.players);
            n += 1;
        }
        assert_eq!((n, replay.checked, replay.diverged), (30, 30, None));
        // Disturbed after frame 17 (index): the state after 19 frames is
        // the first that the next update can't hide, and the replay keeps
        // going.
        let mut g = Summer { sum: 0, dt: 0.0 };
        let mut replay = Replay::new(&bytes, "summer").unwrap();
        while let Some(r) = replay.step(&mut g, &mut fake, &mut Mute) {
            let (frame, _) = r.unwrap();
            if frame.index == 17 {
                g.sum ^= 1;
            }
        }
        let d = replay.diverged.unwrap();
        assert_eq!(d.frame, 19);
        assert_ne!(d.expected, d.got);
        // Another game's recording, another start.
        assert_eq!(
            Replay::new(&bytes, "castle64").unwrap_err(),
            ReplayError::WrongGame
        );
        let g = Summer { sum: 9, dt: 0.0 };
        let mut replay = Replay::new(&bytes, "summer").unwrap();
        assert!(matches!(replay.start(&g), Check::Diverged { .. }));
        assert_eq!(replay.diverged.unwrap().frame, 0);
    }

    /// Issue #117: a recording that starts from a mid-game snapshot (v2)
    /// replays to the same end as the whole run; one without a snapshot is
    /// still v1, byte for byte; a snapshot the game refuses or a damaged
    /// length is an error, not a panic.
    #[test]
    fn a_snapshot_recording_replays_from_the_middle() {
        let s = session(30);
        let whole = recorded_game(&s);
        assert_eq!(Header::parse(&whole).unwrap().version, VERSION);
        // Play 12 frames, snapshot, record the other 18 from there.
        let mut g = Summer { sum: 0, dt: 0.0 };
        for (p, dt) in &s[..12] {
            crate::Game::update(&mut g, &p.players[0], &mut Mute, *dt);
        }
        let mut state = [0u8; 12];
        let n = crate::Game::save_state(&g, &mut state).unwrap();
        let mut header = Header::new("summer", (320, 240), 2, 1);
        header.start_frame = 12;
        header.start_hash = crate::Game::state_hash(&g).unwrap();
        let mut out = std::vec::Vec::new();
        let mut sink = |b: &[u8]| out.extend_from_slice(b);
        let mut session_rec = Session::record_from(header, &state[..n], &mut sink);
        assert_eq!(session_rec.start(&g).map(|h| h[..4] == MAGIC), Some(true));
        for (p, dt) in &s[12..] {
            crate::Game::update(&mut g, &p.players[0], &mut Mute, *dt);
            session_rec.after(&g, p, *dt, &mut sink);
        }
        let head = session_rec.finish_header().unwrap();
        out[..HEADER_LEN].copy_from_slice(&head);
        let end = crate::Game::state_hash(&g).unwrap();
        let h = Header::parse(&out).unwrap();
        assert_eq!(
            (h.version, h.has_snapshot(), h.start_frame, h.frames),
            (2, true, 12, 18)
        );
        assert_eq!(Reader::new(&out).unwrap().snapshot(), Some(&state[..]));
        // A fresh game replays it: restored, the start matches, the end too.
        let mut fresh = Summer { sum: 0, dt: 0.0 };
        let mut fake = Fake {
            hosted: crate::HostedPlayers::new(),
        };
        let mut replay = Session::replay(&out, "summer", None).unwrap();
        assert!(replay.restore(&mut fresh));
        replay.start(&fresh);
        let mut frames = 0;
        while let Some((p, dt)) = replay.input(&PlayersInput::NONE, 0.0) {
            crate::Game::update_with(&mut fresh, &mut fake, &p.players[0], &mut Mute, dt);
            replay.after(&fresh, &p, dt, &mut |_: &[u8]| {});
            frames += 1;
        }
        assert_eq!(frames, 18);
        let r = replay.replay_state().unwrap();
        assert_eq!((r.diverged, r.checked, r.last_hash), (None, 18, Some(end)));
        // Without the restore the start differs: diverged at frame 0.
        let mut skip = Replay::new(&out, "summer").unwrap();
        assert!(matches!(
            skip.start(&Summer { sum: 0, dt: 0.0 }),
            Check::Diverged { .. }
        ));
        // A game that refuses the snapshot says so.
        let mut short = out.clone();
        short[HEADER_LEN..HEADER_LEN + 4].copy_from_slice(&11u32.to_le_bytes());
        short.remove(HEADER_LEN + 4);
        let mut r = Replay::new(&short, "summer").unwrap();
        assert!(!r.restore(&mut Summer { sum: 0, dt: 0.0 }));
        // Damaged lengths and flags.
        let mut huge = out.clone();
        huge[HEADER_LEN..HEADER_LEN + 4].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(Reader::new(&huge).unwrap_err(), ReplayError::Corrupt);
        assert_eq!(
            Reader::new(&out[..HEADER_LEN + 6]).unwrap_err(),
            ReplayError::Truncated
        );
        let mut v1_flag = whole.clone();
        v1_flag[6] |= FLAG_SNAPSHOT as u8;
        assert_eq!(Reader::new(&v1_flag).unwrap_err(), ReplayError::Corrupt);
        // Rewinding starts at the first frame, after the snapshot.
        let mut r = Reader::new(&out).unwrap();
        let first = r.next_frame().unwrap().unwrap();
        r.next_frame();
        r.rewind();
        assert_eq!(r.next_frame().unwrap().unwrap(), first);
    }

    /// Fingers as a tracker gives them: two land, one moves, one lifts, and
    /// the pointer goes back to the mouse.
    fn finger_session() -> std::vec::Vec<(PlayersInput, f32)> {
        use crate::touch::{TouchPoint, TouchTracker};
        let mut t = TouchTracker::<Vec2>::new();
        (0..8)
            .map(|f| {
                match f {
                    1 => {
                        t.down(0, Vec2::new(10.0, 20.0));
                        t.down(1, Vec2::new(-4.0, 500.5));
                    }
                    3 => t.moved(0, Vec2::new(11.0, 20.0)),
                    5 => {
                        t.up(0, Vec2::new(11.0, 20.0));
                        t.cancel(1);
                    }
                    _ => {}
                }
                let mut s = InputState::IDLE;
                let finger = t.frame_into(&mut s, |position, _| TouchPoint {
                    position,
                    screen: 0,
                    inside: position.x >= 0.0,
                });
                if (1..7).contains(&f) {
                    s.set_pointer_from_touch(finger);
                }
                (PlayersInput::single(s), 1.0 / 60.0)
            })
            .collect()
    }

    /// Issue #199: fingers round-trip through a recording bit for bit, and
    /// replaying them reaches the same game state.
    #[test]
    fn a_recording_holds_the_fingers() {
        let s = finger_session();
        assert_eq!(s[1].0.players[0].touches().len(), 2);
        assert!(s[6].0.players[0].touches().is_empty());
        let bytes = record(&s, 1);
        let mut r = Reader::new(&bytes).unwrap();
        for (i, (p, _)) in s.iter().enumerate() {
            let f = r.next_frame().unwrap().unwrap();
            assert_eq!(f.players.players[0], p.players[0], "frame {i}");
        }
        assert!(r.next_frame().is_none());
        // A cut recording is an error, never a panic.
        for cut in HEADER_LEN..bytes.len() {
            let mut r = Reader::new(&bytes[..cut]).unwrap();
            let end = loop {
                match r.next_frame() {
                    Some(Ok(_)) => {}
                    end => break end,
                }
            };
            assert!(matches!(end, Some(Err(_))), "cut at {cut}: {end:?}");
        }
    }

    /// Issue #199: a replay drops the same presses the player's run did.
    #[test]
    fn a_recording_holds_a_cancelled_press() {
        let mut held = InputState::IDLE;
        held.set_pointer_button(crate::PointerButton::Primary, true);
        let mut lost = InputState::IDLE;
        lost.set_pointer_cancelled(true);
        let dt = 1.0f32 / 60.0;
        let s = [held, lost, InputState::IDLE].map(|i| (PlayersInput::single(i), dt));
        let bytes = record(&s, 0);
        let mut r = Reader::new(&bytes).unwrap();
        for (p, _) in &s {
            let f = r.next_frame().unwrap().unwrap();
            assert_eq!(f.players.players[0], p.players[0]);
        }
    }

    /// Issue #199: the finger field is checked as it is read.
    #[test]
    fn a_tampered_finger_field_is_corrupt() {
        let mut s = InputState::IDLE;
        s.push_touch(Touch {
            id: 1,
            position: Vec2::new(2.0, 3.0),
            phase: TouchPhase::Began,
            screen: 0,
        });
        let bytes = record(&[(PlayersInput::single(s), 1.0 / 60.0)], 0);
        // Head, dt, connected, field mask, then the field.
        let meta = HEADER_LEN + 1 + 4 + 1 + 2;
        let (phase, screen) = (meta + 13, meta + 14);
        assert_eq!(
            (bytes[meta], bytes[phase], bytes[screen]),
            (1, TouchPhase::Began as u8, 0)
        );
        let read = |at: usize, value: u8| {
            let mut b = bytes.clone();
            b[at] = value;
            Reader::new(&b).unwrap().next_frame().unwrap().err()
        };
        // Reserved bits, more fingers than any target, no such phase or screen.
        for (at, value) in [
            (meta, 0x09),
            (meta, 0x11),
            (meta, 0x21),
            (meta, 0x41),
            (meta, 6),
            (meta, 7),
            (phase, 5),
            (phase, 255),
            (screen, 2),
        ] {
            assert_eq!(read(at, value), Some(ReplayError::Corrupt), "{at}: {value}");
        }
        assert_eq!(read(screen, 1), None);
    }

    /// Issue #199: a recording without fingers has the bytes it had before
    /// them (hand-written here), so old ones read and new ones don't grow.
    #[test]
    fn a_recording_without_touches_is_byte_for_byte_the_old_format() {
        let mut a = InputState::IDLE;
        a.set(Button::A, true);
        let mut b = a;
        b.pointer = Some(Vec2::new(10.0, 20.0));
        b.set_pointer_button(crate::PointerButton::Primary, true);
        let dt = 1.0f32 / 60.0;
        let s = [
            (PlayersInput::single(a), dt),
            (PlayersInput::single(b), dt),
            (PlayersInput::single(b), dt),
        ];
        let mut golden = std::vec::Vec::new();
        // Frame 0: head (dt, connected, player 0), dt, the connected bits,
        // field mask (buttons), buttons.
        golden.push(0x15);
        golden.extend_from_slice(&dt.to_bits().to_le_bytes());
        golden.push(1);
        golden.extend_from_slice(&1u16.to_le_bytes());
        golden.extend_from_slice(&a.button_bits().to_le_bytes());
        // Frame 1: pointer and its button.
        golden.push(0x10);
        golden.extend_from_slice(&((1u16 << 4) | (1 << 5)).to_le_bytes());
        golden.push(1);
        golden.extend_from_slice(&10.0f32.to_bits().to_le_bytes());
        golden.extend_from_slice(&20.0f32.to_bits().to_le_bytes());
        golden.push(0);
        golden.push(b.pointer_bits());
        // Frame 2: nothing changed.
        golden.push(0);
        let bytes = record(&s, 0);
        assert_eq!(&bytes[HEADER_LEN..], &golden[..]);
        let mut r = Reader::new(&bytes).unwrap();
        for (p, _) in &s {
            assert_eq!(
                r.next_frame().unwrap().unwrap().players.players[0],
                p.players[0]
            );
        }
    }

    /// Issue #199: a target that stores no finger (the N64) refuses a
    /// recording that has them, and a refused replay doesn't pass.
    #[test]
    fn touches_a_target_cannot_store_are_refused() {
        assert_eq!(check_touches(0, 0), Ok(()));
        assert_eq!(check_touches(1, 0), Err(ReplayError::NoTouches));
        assert_eq!(check_touches(5, 5), Ok(()));
        assert_eq!(check_touches(6, 5), Err(ReplayError::Corrupt));
        // The N64's path: a reader that stores none, over a real recording.
        let bytes = record(&finger_session(), 0);
        let mut session = Session::replay_any(&bytes, None).unwrap();
        if let SessionMode::Replay { replay, .. } = &mut session.mode {
            replay.reader.touch_capacity = 0;
        }
        let mut fed = 0;
        while session.input(&PlayersInput::NONE, 0.0).is_some() {
            fed += 1;
        }
        assert_eq!(fed, 1, "the frame before the fingers");
        let mut line = std::string::String::new();
        session.verdict("n64", &mut line).unwrap();
        assert!(
            line.starts_with("TRINO_REPLAY: refused at frame 1: the recording has touches"),
            "{line}"
        );
    }
}
