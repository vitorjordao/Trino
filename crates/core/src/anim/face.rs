//! Faces (issue #397, ADR 0117): one list of expressions per character, shown
//! by face **joints** on the PC and the Web and by small **drawings** on the
//! 3DS, the N64 and the PC's console profiles ([`FaceTier`]).
//!
//! The list is `assets/art/<name>.face.ron`, baked to the blob `face/<name>`
//! (`TFAC`, [`FaceRig`]). The game owns a [`Face`] per character, asks for
//! names and weights, and never knows how the target shows them:
//!
//! ```ignore
//! face.set(Expr::JOY, 0.7);
//! face.look_at(world_point);
//! face.speak(Vowel::A, 0.5);
//! face.update(&rig, &head_world, dt);                 // blinks, glances, fades
//! params.anim = r.pose_face(model, params.anim, &world, &rig, &face);  // joints
//! r.draw_face_cells(eyes, mouth, &head_world, &rig, &face, &params);   // cells
//! ```
//!
//! Both calls do nothing on the other tier, so the same code runs everywhere.
//!
//! **Presentation only.** A [`Face`] reads the head's world matrix (which
//! follows animation), the frame's `dt` (which differs between machines) and
//! its own [`Rng`], and nothing in the simulation reads it back: keep it out
//! of [`Game::state_hash`](crate::Game::state_hash) and out of saves. A replay
//! then has the same hash with faces on, off, or on another tier.
//!
//! **Spaces.** A pose turns and moves a joint in the model's **rest space** as
//! exported (glTF: Y up, the character faces +Z, its left is +X), about that
//! joint's rest position, whatever its bone roll. `head_world` is the world
//! matrix of the **head joint** ([`Renderer::joint_world`]); for a head that
//! never moves, `world.mul(&rig.head_rest())`.

use super::{rd_f32, rd_u32};
use crate::asset::asset_id;
use crate::caps::Caps;
use crate::math::Vec3;
use crate::math3d::{Mat34, Quat, atan2, sqrt};
use crate::platform::{BlobId, Platform};
use crate::render::{AnimRef, Material, ModelId, ModelParams, Renderer, SpriteId};
use crate::rng::Rng;
use crate::scalar::{clamp01, move_towards};

/// The four-character code of a face blob.
pub const MAGIC: [u8; 4] = *b"TFAC";
/// The blob's version.
pub const VERSION: u16 = 1;

/// Flag: the blob holds joint poses (the PC and the Web).
pub const HAS_POSES: u16 = 1;
/// Flag: the blob holds drawings (the consoles, and the PC for its console
/// profiles).
pub const HAS_CELLS: u16 = 2;
/// Flag: the model was baked with `mirror_x`, so the character's left is -X.
pub const MIRRORED: u16 = 4;

/// Joints a face may turn, the joints under them included.
pub const MAX_FACE_JOINTS: usize = 64;
/// Expressions a rig may hold.
pub const MAX_EXPRS: usize = 64;
/// Pose entries (joint × expression) a rig may hold.
pub const MAX_ENTRIES: usize = 4096;
/// Drawings per part (eyes, mouth).
pub const MAX_CELLS: usize = 32;
/// Clip events a rig may know.
pub const MAX_EVENTS: usize = 256;
/// Expressions a [`Face`] holds at once; past it the weakest makes room.
pub const MAX_ACTIVE: usize = 16;

/// Bytes of the header.
pub const HEADER_BYTES: usize = 144;
/// `u16 joint, u8 parent, u8 flags, f32[9] rest-to-joint, f32 inverse scale`.
pub const JOINT_BYTES: usize = 44;
/// `u32 name, u16 first entry, u16 count`.
pub const EXPR_BYTES: usize = 8;
/// `u8 joint slot, u8[3] zero, f32[3] turn (radians), f32[3] move`.
pub const ENTRY_BYTES: usize = 28;
/// `u32 name, u32 sprite`.
pub const CELL_BYTES: usize = 8;
/// `u32 event, u32 expression, f32 weight, f32 fade seconds`.
pub const EVENT_RECORD_BYTES: usize = 16;

/// Parent slot of a face joint whose parent is none of the face's.
pub const NO_PARENT: u8 = 0xFF;
/// Joint flag: the left eye ([`Face::look_at`] turns it).
pub const EYE_LEFT: u8 = 1;
/// Joint flag: the right eye.
pub const EYE_RIGHT: u8 = 2;
/// Joint flag: an upper lid that follows the gaze.
pub const LID_UP: u8 = 4;

/// The weight from which a drawing shows.
const CELL_ON: f32 = 0.25;
/// The closedness from which the closed-eyes drawing shows.
const BLINK_ON: f32 = 0.5;
/// The share of the gaze's limit from which a look drawing shows.
const LOOK_ON: f32 = 0.35;
/// How fast eyes move, radians per second.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
const SACCADE: f32 = 10.0;
#[cfg(any(target_os = "none", target_os = "horizon"))]
const SACCADE: f32 = 100.0;

/// An expression's identity: the FNV-1a of its name, like clip and asset
/// handles. A game's own names work as the standard ones do.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct ExprId(pub u32);

impl ExprId {
    pub const fn from_name(name: &str) -> ExprId {
        ExprId(asset_id(name))
    }
}

/// The standard expressions (the vowels are [`Vowel`]).
pub struct Expr;

impl Expr {
    pub const BROW_UP: ExprId = ExprId::from_name("brow_up");
    pub const BROW_DOWN: ExprId = ExprId::from_name("brow_down");
    pub const JOY: ExprId = ExprId::from_name("joy");
    pub const ANGER: ExprId = ExprId::from_name("anger");
    pub const SORROW: ExprId = ExprId::from_name("sorrow");
    pub const SURPRISE: ExprId = ExprId::from_name("surprise");
    /// The character's left eye closed.
    pub const BLINK_L: ExprId = ExprId::from_name("blink_l");
    /// The character's right eye closed.
    pub const BLINK_R: ExprId = ExprId::from_name("blink_r");
}

/// A mouth shape of speech.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Vowel {
    A,
    I,
    U,
    E,
    O,
}

impl Vowel {
    pub const ALL: [Vowel; 5] = [Vowel::A, Vowel::I, Vowel::U, Vowel::E, Vowel::O];

    pub const fn name(self) -> &'static str {
        match self {
            Vowel::A => "a",
            Vowel::I => "i",
            Vowel::U => "u",
            Vowel::E => "e",
            Vowel::O => "o",
        }
    }

    pub const fn expr(self) -> ExprId {
        ExprId::from_name(self.name())
    }
}

/// How a target shows a face ([`Caps::face_tier`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum FaceTier {
    /// Face joints, blended (PC native, Web).
    Joints,
    /// One drawing per part, the strongest expression's (3DS, N64, the PC's
    /// console profiles).
    Cells,
}

/// The expression, weight and fade time of a clip event named
/// `face:<expression>:<weight>[:<seconds>]`; `None` for any other name. Plain
/// decimals: no sign, no exponent.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn parse_event(name: &str) -> Option<(ExprId, f32, f32)> {
    let mut parts = name.strip_prefix("face:")?.split(':');
    let expr = parts.next().filter(|e| !e.is_empty())?;
    let weight = decimal(parts.next()?)?;
    let seconds = match parts.next() {
        Some(s) => decimal(s)?,
        None => 0.0,
    };
    parts
        .next()
        .is_none()
        .then(|| (ExprId::from_name(expr), clamp01(weight), seconds))
}

/// `12`, `0.7`, `.5`: a tiny parser, so no float parser is linked.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn decimal(s: &str) -> Option<f32> {
    let (mut v, mut place, mut digits, mut dot) = (0.0f32, 1.0f32, 0, false);
    for c in s.bytes() {
        match c {
            b'0'..=b'9' => {
                digits += 1;
                if digits > 9 {
                    return None;
                }
                let d = (c - b'0') as f32;
                if dot {
                    place *= 0.1;
                    v += d * place;
                } else {
                    v = v * 10.0 + d;
                }
            }
            b'.' if !dot => dot = true,
            _ => return None,
        }
    }
    (digits > 0).then_some(v)
}

/// Why a face blob was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FaceError {
    /// Not `TFAC`.
    Magic,
    /// A version this build does not read.
    Version,
    /// The length does not match the counts.
    Length,
    /// A count, index or number out of its range.
    Value,
}

impl core::fmt::Display for FaceError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            FaceError::Magic => "not a face blob",
            FaceError::Version => "a face blob of an unknown version",
            FaceError::Length => "a truncated or oversized face blob",
            FaceError::Value => "a face blob with a value out of range",
        })
    }
}

/// The automatic life of a face, as authored (angles in radians here).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Life {
    /// Seconds between blinks, least and most.
    pub blink: [f32; 2],
    /// Seconds to close and to open the lids.
    pub close: f32,
    pub open: f32,
    /// Seconds between small eye movements, least and most.
    pub glance: [f32; 2],
    /// How far a glance goes, radians.
    pub glance_angle: f32,
}

/// A parsed face blob: a view over its bytes.
#[derive(Clone, Copy, Debug)]
pub struct FaceRig<'a> {
    flags: u16,
    model: ModelId,
    distance: f32,
    life: Life,
    yaw_limit: f32,
    pitch_limit: f32,
    lids: f32,
    head_inverse: Mat34,
    head_position: Vec3,
    eye_center: Vec3,
    joint_count: u16,
    head: u16,
    joints: &'a [u8],
    exprs: &'a [u8],
    entries: &'a [u8],
    eyes: &'a [u8],
    mouth: &'a [u8],
    events: &'a [u8],
}

impl<'a> FaceRig<'a> {
    /// Parse and validate a `TFAC` blob. Never panics on bad data.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn parse(bytes: &'a [u8]) -> Result<FaceRig<'a>, FaceError> {
        if bytes.get(..4) != Some(MAGIC.as_slice()) {
            return Err(FaceError::Magic);
        }
        if bytes.len() < HEADER_BYTES {
            return Err(FaceError::Length);
        }
        let u16_at = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        if u16_at(4) != VERSION {
            return Err(FaceError::Version);
        }
        let flags = u16_at(6);
        let f = |at: usize| rd_f32(bytes, at);
        // Every header float, finite and of a sane size.
        if (3..32).any(|i| !sane(f(i * 4))) {
            return Err(FaceError::Value);
        }
        let joint_count = u16_at(128);
        let counts = [
            (u16_at(130) as usize, JOINT_BYTES, MAX_FACE_JOINTS),
            (u16_at(132) as usize, EXPR_BYTES, MAX_EXPRS),
            (u16_at(134) as usize, ENTRY_BYTES, MAX_ENTRIES),
            (u16_at(136) as usize, CELL_BYTES, MAX_CELLS),
            (u16_at(138) as usize, CELL_BYTES, MAX_CELLS),
            (u16_at(140) as usize, EVENT_RECORD_BYTES, MAX_EVENTS),
        ];
        let mut parts: [&[u8]; 6] = [&[]; 6];
        let mut at = HEADER_BYTES;
        for (part, (n, size, max)) in parts.iter_mut().zip(counts) {
            if n > max {
                return Err(FaceError::Value);
            }
            // (The counts are bounded, so this cannot overflow.)
            *part = bytes.get(at..at + n * size).ok_or(FaceError::Length)?;
            at += n * size;
        }
        if at != bytes.len() {
            return Err(FaceError::Length);
        }
        let [joints, exprs, entries, eyes, mouth, events] = parts;
        let mut head_inverse = Mat34::IDENTITY;
        for (i, cell) in head_inverse.m.as_flattened_mut().iter_mut().enumerate() {
            *cell = f(56 + i * 4);
        }
        let v3 = |at: usize| Vec3::new(f(at), f(at + 4), f(at + 8));
        let life = Life {
            blink: [f(16), f(20)],
            close: f(24),
            open: f(28),
            glance: [f(32), f(36)],
            glance_angle: f(40),
        };
        let ordered = |r: [f32; 2]| r[0] >= 0.0 && r[0] <= r[1];
        let distance = f(12);
        if !(ordered(life.blink) && ordered(life.glance))
            || life.close < 0.0
            || life.open < 0.0
            || life.glance_angle < 0.0
            || f(44) < 0.0
            || f(48) < 0.0
            || distance < 0.0
            || joint_count as usize > crate::render3d::MAX_JOINTS_WIDE
        {
            return Err(FaceError::Value);
        }
        for (i, r) in joints.as_chunks::<JOINT_BYTES>().0.iter().enumerate() {
            let joint = u16::from_le_bytes([r[0], r[1]]);
            let parent = r[2];
            if joint >= joint_count
                || (parent != NO_PARENT && parent as usize >= i)
                || (0..10).any(|k| !sane(rd_f32(r, 4 + k * 4)))
            {
                return Err(FaceError::Value);
            }
        }
        let n_entries = entries.len() / ENTRY_BYTES;
        for r in exprs.as_chunks::<EXPR_BYTES>().0.iter() {
            let first = u16::from_le_bytes([r[4], r[5]]) as usize;
            let count = u16::from_le_bytes([r[6], r[7]]) as usize;
            if first + count > n_entries {
                return Err(FaceError::Value);
            }
        }
        let n_joints = joints.len() / JOINT_BYTES;
        for r in entries.as_chunks::<ENTRY_BYTES>().0.iter() {
            if r[0] as usize >= n_joints || (0..6).any(|k| !sane(rd_f32(r, 4 + k * 4))) {
                return Err(FaceError::Value);
            }
        }
        for r in events.as_chunks::<EVENT_RECORD_BYTES>().0.iter() {
            let (w, s) = (rd_f32(r, 8), rd_f32(r, 12));
            if !(sane(w) && sane(s)) || s < 0.0 {
                return Err(FaceError::Value);
            }
        }
        Ok(FaceRig {
            flags,
            model: ModelId(rd_u32(bytes, 8)),
            distance,
            life,
            yaw_limit: f(44),
            pitch_limit: f(48),
            lids: f(52),
            head_inverse,
            head_position: v3(104),
            eye_center: v3(116),
            joint_count,
            head: u16_at(142),
            joints,
            exprs,
            entries,
            eyes,
            mouth,
            events,
        })
    }

    /// The blob's flags ([`HAS_POSES`], [`HAS_CELLS`]).
    pub fn flags(&self) -> u16 {
        self.flags
    }

    /// The model the face was authored on (`models/x`).
    pub fn model(&self) -> ModelId {
        self.model
    }

    /// The model's joint count the poses were baked for (0 without poses).
    pub fn joint_count(&self) -> usize {
        self.joint_count as usize
    }

    /// The head joint's index in that model.
    pub fn head_joint(&self) -> usize {
        self.head as usize
    }

    /// World units from the camera past which the face rests.
    pub fn distance(&self) -> f32 {
        self.distance
    }

    pub fn life(&self) -> Life {
        self.life
    }

    /// The gaze's `(yaw, pitch)` limits, radians.
    pub fn gaze_limits(&self) -> (f32, f32) {
        (self.yaw_limit, self.pitch_limit)
    }

    /// The head joint's matrix in the model's rest space: `world.mul(&..)` is
    /// `head_world` for a head that never moves.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn head_rest(&self) -> Mat34 {
        affine_inverse(&self.head_inverse).unwrap_or(Mat34::IDENTITY)
    }

    /// Model rest space to the head joint's space.
    pub fn head_inverse(&self) -> Mat34 {
        self.head_inverse
    }

    /// The head joint's rest position in model space.
    pub fn head_position(&self) -> Vec3 {
        self.head_position
    }

    /// Joints the face turns (the joints under them included).
    pub fn face_joint_count(&self) -> usize {
        self.joints.len() / JOINT_BYTES
    }

    /// Model joint index and flags of face joint `slot`.
    pub fn face_joint(&self, slot: usize) -> Option<(usize, u8)> {
        let r = self
            .joints
            .get(slot * JOINT_BYTES..(slot + 1) * JOINT_BYTES)?;
        Some((u16::from_le_bytes([r[0], r[1]]) as usize, r[3]))
    }

    /// Whether the rig has a pose named `expr`.
    pub fn has_pose(&self, expr: ExprId) -> bool {
        self.pose_of(expr).is_some()
    }

    /// The entry records of `expr`'s pose.
    fn pose_of(&self, expr: ExprId) -> Option<&'a [u8]> {
        for r in self.exprs.as_chunks::<EXPR_BYTES>().0.iter() {
            if rd_u32(r, 0) == expr.0 {
                let first = u16::from_le_bytes([r[4], r[5]]) as usize;
                let count = u16::from_le_bytes([r[6], r[7]]) as usize;
                return self
                    .entries
                    .get(first * ENTRY_BYTES..(first + count) * ENTRY_BYTES);
            }
        }
        None
    }

    /// The eye drawing named `name` (`neutral`, `blink`, an expression,
    /// `look_l`, ...).
    pub fn eye_cell(&self, name: ExprId) -> Option<SpriteId> {
        cell(self.eyes, name)
    }

    /// The mouth drawing named `name`.
    pub fn mouth_cell(&self, name: ExprId) -> Option<SpriteId> {
        cell(self.mouth, name)
    }

    /// The `(expression, weight, seconds)` of a clip event the rig knows.
    pub fn event(&self, id: crate::anim::EventId) -> Option<(ExprId, f32, f32)> {
        self.events
            .as_chunks::<EVENT_RECORD_BYTES>()
            .0
            .iter()
            .find(|r| rd_u32(&r[..], 0) == id.0)
            .map(|r| {
                (
                    ExprId(rd_u32(&r[..], 4)),
                    rd_f32(&r[..], 8),
                    rd_f32(&r[..], 12),
                )
            })
    }
}

/// Finite, and small enough that no sum or product of a few overflows.
fn sane(v: f32) -> bool {
    v > -1.0e9 && v < 1.0e9
}

fn cell(cells: &[u8], name: ExprId) -> Option<SpriteId> {
    cells
        .as_chunks::<CELL_BYTES>()
        .0
        .iter()
        .find(|r| rd_u32(&r[..], 0) == name.0)
        .map(|r| SpriteId(rd_u32(&r[..], 4)))
}

/// The inverse of an affine matrix; `None` when it is flat.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn affine_inverse(m: &Mat34) -> Option<Mat34> {
    let a = &m.m;
    let cof =
        |r0: usize, r1: usize, c0: usize, c1: usize| a[r0][c0] * a[r1][c1] - a[r0][c1] * a[r1][c0];
    let c = [
        [cof(1, 2, 1, 2), -cof(0, 2, 1, 2), cof(0, 1, 1, 2)],
        [-cof(1, 2, 0, 2), cof(0, 2, 0, 2), -cof(0, 1, 0, 2)],
        [cof(1, 2, 0, 1), -cof(0, 2, 0, 1), cof(0, 1, 0, 1)],
    ];
    let det = a[0][0] * c[0][0] + a[0][1] * c[1][0] + a[0][2] * c[2][0];
    if !(det > 1.0e-12 || det < -1.0e-12) {
        return None;
    }
    let inv = 1.0 / det;
    let mut out = [[0.0f32; 4]; 3];
    for (r, row) in out.iter_mut().enumerate() {
        for k in 0..3 {
            row[k] = c[r][k] * inv;
        }
        row[3] = -(row[0] * a[0][3] + row[1] * a[1][3] + row[2] * a[2][3]);
    }
    Some(Mat34 { m: out })
}

/// A face blob read through the platform, re-parsed when it changes (live
/// reload). Fetch it in `update_with`, where the platform is.
pub struct FaceBlob {
    id: BlobId,
    bytes: Option<&'static [u8]>,
    rig: Option<FaceRig<'static>>,
    /// Why the last bytes did not parse.
    pub error: Option<FaceError>,
}

impl FaceBlob {
    pub const fn from_id(id: BlobId) -> FaceBlob {
        FaceBlob {
            id,
            bytes: None,
            rig: None,
            error: None,
        }
    }

    /// The blob of `face/<name>`: `FaceBlob::new("hero")`.
    pub fn new(name: &str) -> FaceBlob {
        let mut path = crate::text::TextBuf::<64>::new();
        let _ = core::fmt::Write::write_fmt(&mut path, format_args!("face/{name}"));
        FaceBlob::from_id(BlobId::from_path(path.as_str()))
    }

    /// The rig, `None` while it is missing or broken ([`error`](Self::error)).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn get(&mut self, platform: &dyn Platform) -> Option<FaceRig<'static>> {
        let bytes = platform.blob(self.id);
        if bytes.map(<[u8]>::as_ptr) != self.bytes.map(<[u8]>::as_ptr) {
            self.bytes = bytes;
            self.rig = None;
            self.error = None;
            if let Some(b) = bytes {
                match FaceRig::parse(b) {
                    Ok(r) => self.rig = Some(r),
                    Err(e) => self.error = Some(e),
                }
            }
        }
        self.rig
    }

    /// The rig as last fetched.
    pub fn rig(&self) -> Option<FaceRig<'static>> {
        self.rig
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Slot {
    /// 0: empty.
    id: u32,
    weight: f32,
    target: f32,
    /// Weight per second toward `target`; 0: there.
    rate: f32,
}

impl Slot {
    const EMPTY: Slot = Slot {
        id: 0,
        weight: 0.0,
        target: 0.0,
        rate: 0.0,
    };
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Look {
    Ahead,
    Point,
    Dir,
}

/// One character's face, owned by the game: what it shows and where it looks.
/// Presentation only (see the [module](self)).
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Face {
    slots: [Slot; MAX_ACTIVE],
    look: Look,
    /// The point or direction looked at, world space.
    target: Vec3,
    /// Where the eyes are, radians: yaw toward the character's left, pitch up.
    yaw: f32,
    pitch: f32,
    glance: [f32; 2],
    glance_in: f32,
    /// Seconds to the next blink; negative: not yet drawn.
    blink_in: f32,
    /// Seconds into the running blink; negative: none.
    blink_at: f32,
    /// The automatic blink's closedness, 0..=1.
    blink: f32,
    rng: Rng,
    life: bool,
}

impl Face {
    /// A face at rest, its blinks and glances drawn from `seed` (give each
    /// character its own, or they blink together).
    pub const fn new(seed: u64) -> Face {
        Face {
            slots: [Slot::EMPTY; MAX_ACTIVE],
            look: Look::Ahead,
            target: Vec3::ZERO,
            yaw: 0.0,
            pitch: 0.0,
            glance: [0.0; 2],
            glance_in: 0.0,
            blink_in: -1.0,
            blink_at: -1.0,
            blink: 0.0,
            rng: Rng::new(seed),
            life: true,
        }
    }

    /// Automatic blinking and glances on or off.
    pub fn life(&mut self, on: bool) {
        self.life = on;
        if !on {
            self.blink = 0.0;
            self.blink_at = -1.0;
            self.glance = [0.0; 2];
        }
    }

    pub fn is_alive(&self) -> bool {
        self.life
    }

    /// Show `expr` at `weight` (0..=1) now.
    pub fn set(&mut self, expr: ExprId, weight: f32) {
        self.fade(expr, weight, 0.0);
    }

    /// Move `expr` to `weight` over `seconds`.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    #[inline(never)]
    pub fn fade(&mut self, expr: ExprId, weight: f32, seconds: f32) {
        if expr.0 == 0 {
            return;
        }
        let weight = clamp01(weight);
        let i = match self.slots.iter().position(|s| s.id == expr.0) {
            Some(i) => i,
            None if weight == 0.0 => return,
            None => match self.slots.iter().position(|s| s.id == 0) {
                Some(i) => i,
                None => {
                    // Full: the weakest makes room.
                    let mut low = 0;
                    for k in 1..MAX_ACTIVE {
                        if self.slots[k].target < self.slots[low].target {
                            low = k;
                        }
                    }
                    low
                }
            },
        };
        let s = &mut self.slots[i];
        if s.id != expr.0 {
            *s = Slot::EMPTY;
            s.id = expr.0;
        }
        s.target = weight;
        let d = (weight - s.weight).max(s.weight - weight);
        s.rate = if seconds > 0.0 { d / seconds } else { 0.0 };
        // (A NaN rate snaps too.)
        if s.rate.is_nan() || s.rate <= 0.0 {
            s.weight = weight;
            s.rate = 0.0;
            if weight == 0.0 {
                *s = Slot::EMPTY;
            }
        }
    }

    /// The current weight of `expr` (the game's, without the automatic
    /// blink).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn weight(&self, expr: ExprId) -> f32 {
        self.slots
            .iter()
            .find(|s| s.id == expr.0 && s.id != 0)
            .map_or(0.0, |s| s.weight)
    }

    /// One mouth shape at `weight`, the other vowels closed. For a mix, use
    /// [`set`](Self::set) with [`Vowel::expr`].
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn speak(&mut self, vowel: Vowel, weight: f32) {
        for v in Vowel::ALL {
            self.set(v.expr(), if v == vowel { weight } else { 0.0 });
        }
    }

    /// Look at a world point until told otherwise.
    pub fn look_at(&mut self, point: Vec3) {
        (self.look, self.target) = (Look::Point, point);
    }

    /// Look along a world direction.
    pub fn look_dir(&mut self, dir: Vec3) {
        (self.look, self.target) = (Look::Dir, dir);
    }

    /// Look straight ahead.
    pub fn look_ahead(&mut self) {
        self.look = Look::Ahead;
    }

    /// The eyes now: `(yaw, pitch)` radians in the head's rest space, yaw
    /// toward the character's left, pitch up.
    pub fn gaze(&self) -> (f32, f32) {
        (self.yaw, self.pitch)
    }

    /// The automatic blink now, 0 open to 1 closed.
    pub fn blinking(&self) -> f32 {
        self.blink
    }

    /// How closed an eye is, the game's weight and the automatic blink
    /// together ([`Expr::BLINK_L`] or [`Expr::BLINK_R`]).
    pub fn closed(&self, blink: ExprId) -> f32 {
        clamp01(self.weight(blink) + self.blink)
    }

    /// A clip event by name, `face:<expression>:<weight>[:<seconds>]`; `false`
    /// for any other. A game holds [`crate::EventId`]s, not names: use
    /// [`clip_event`](Self::clip_event).
    pub fn event(&mut self, name: &str) -> bool {
        let Some((expr, weight, seconds)) = parse_event(name) else {
            return false;
        };
        self.fade(expr, weight, seconds);
        true
    }

    /// A clip event ([`crate::AnimEvent::id`]): the rig lists the project's
    /// `face:` events, so no name has to reach the game.
    pub fn clip_event(&mut self, rig: &FaceRig<'_>, id: crate::anim::EventId) -> bool {
        let Some((expr, weight, seconds)) = rig.event(id) else {
            return false;
        };
        self.fade(expr, weight, seconds);
        true
    }

    /// Advance fades, blinks, glances and the eyes by `dt` seconds.
    /// `head_world` places the head (see the [module](self)).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn update(&mut self, rig: &FaceRig<'_>, head_world: &Mat34, dt: f32) {
        // (A NaN or a stall moves nothing far.)
        let dt = if dt > 0.0 { dt.min(0.25) } else { 0.0 };
        for s in &mut self.slots {
            if s.rate > 0.0 {
                s.weight = move_towards(s.weight, s.target, s.rate * dt);
                if s.weight == s.target {
                    s.rate = 0.0;
                    if s.target == 0.0 {
                        *s = Slot::EMPTY;
                    }
                }
            }
        }
        if self.life {
            self.live(rig.life(), dt);
        }
        let (mut yaw, mut pitch) = self.wanted(rig, head_world);
        (yaw, pitch) = (yaw + self.glance[0], pitch + self.glance[1]);
        let (ly, lp) = rig.gaze_limits();
        let step = SACCADE * dt;
        self.yaw = move_towards(self.yaw, yaw.max(-ly).min(ly), step);
        self.pitch = move_towards(self.pitch, pitch.max(-lp).min(lp), step);
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn live(&mut self, life: Life, dt: f32) {
        if self.blink_at >= 0.0 {
            self.blink_at += dt;
            let (t, close) = (self.blink_at, life.close);
            self.blink = if t < close {
                t / close
            } else if t < close + life.open {
                1.0 - (t - close) / life.open
            } else {
                self.blink_at = -1.0;
                self.blink_in = -1.0;
                0.0
            };
        } else {
            self.blink = 0.0;
        }
        if self.blink_at < 0.0 {
            if self.blink_in < 0.0 {
                self.blink_in = self.rng.range_f32(life.blink[0], life.blink[1]);
            }
            self.blink_in -= dt;
            if self.blink_in < 0.0 {
                self.blink_at = 0.0;
            }
        }
        self.glance_in -= dt;
        if self.glance_in <= 0.0 {
            let a = life.glance_angle;
            self.glance = [self.rng.range_f32(-a, a), self.rng.range_f32(-a, a) * 0.5];
            self.glance_in = self.rng.range_f32(life.glance[0], life.glance[1]);
        }
    }

    /// Yaw and pitch toward what is looked at, before the limits.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn wanted(&self, rig: &FaceRig<'_>, head_world: &Mat34) -> (f32, f32) {
        if self.look == Look::Ahead {
            return (0.0, 0.0);
        }
        // Rest space to the world, as the head is now; back through it.
        let Some(back) = affine_inverse(&head_world.mul(&rig.head_inverse)) else {
            return (0.0, 0.0);
        };
        let d = if self.look == Look::Point {
            back.transform_point(self.target) - rig.eye_center
        } else {
            back.transform_dir(self.target)
        };
        let flat = sqrt(d.x * d.x + d.z * d.z);
        if flat == 0.0 && d.y == 0.0 {
            return (0.0, 0.0);
        }
        (atan2(d.x, d.z), atan2(d.y, flat))
    }

    /// Turn the rig's face joints in `joints`, the model's posed model-space
    /// joint matrices ([`Renderer::pose_joints`]), for
    /// [`Renderer::push_joint_pose`]. `false`, and nothing changed, when the
    /// slice is not of the rig's model or the target shows drawings.
    #[cfg(not(any(target_os = "none", target_os = "horizon")))]
    pub fn apply(&self, rig: &FaceRig<'_>, joints: &mut [Mat34]) -> bool {
        let n = rig.face_joint_count();
        if rig.joint_count() == 0 || joints.len() != rig.joint_count() {
            return false;
        }
        let mut turn = [Vec3::ZERO; MAX_FACE_JOINTS];
        let mut shift = [Vec3::ZERO; MAX_FACE_JOINTS];
        for s in &self.slots {
            let id = ExprId(s.id);
            if s.id == 0 || id == Expr::BLINK_L || id == Expr::BLINK_R {
                continue;
            }
            for e in rig
                .pose_of(id)
                .unwrap_or(&[])
                .as_chunks::<ENTRY_BYTES>()
                .0
                .iter()
            {
                let (i, t, m) = entry(e);
                turn[i] += t * s.weight;
                shift[i] += m * s.weight;
            }
        }
        // Upper lids follow the eyes: looking down turns them about +X.
        for (i, t) in turn.iter_mut().enumerate().take(n) {
            if rig.face_joint(i).is_some_and(|(_, f)| f & LID_UP != 0) {
                t.x -= self.pitch * rig.lids;
            }
        }
        // Then the blinks: whatever was added, never past the closed pose,
        // and exactly it when closed.
        for blink in [Expr::BLINK_L, Expr::BLINK_R] {
            let b = self.closed(blink);
            for e in rig
                .pose_of(blink)
                .unwrap_or(&[])
                .as_chunks::<ENTRY_BYTES>()
                .0
                .iter()
            {
                let (i, t, m) = entry(e);
                turn[i] = toward_closed(turn[i], t, b);
                shift[i] = toward_closed(shift[i], m, b);
            }
        }
        // Each joint's own change, in its space.
        let mut local = [None; MAX_FACE_JOINTS];
        let mut parent = [NO_PARENT; MAX_FACE_JOINTS];
        let mut joint = [0usize; MAX_FACE_JOINTS];
        let mut changed = [false; MAX_FACE_JOINTS];
        for i in 0..n {
            let r = &rig.joints[i * JOINT_BYTES..(i + 1) * JOINT_BYTES];
            joint[i] = u16::from_le_bytes([r[0], r[1]]) as usize;
            parent[i] = r[2];
            let eye = r[3] & (EYE_LEFT | EYE_RIGHT) != 0 && (self.yaw != 0.0 || self.pitch != 0.0);
            if eye || turn[i] != Vec3::ZERO || shift[i] != Vec3::ZERO {
                let mut to = Mat34::IDENTITY;
                for (k, v) in to.m.iter_mut().enumerate() {
                    for (c, cell) in v.iter_mut().take(3).enumerate() {
                        *cell = rd_f32(r, 4 + (k * 3 + c) * 4);
                    }
                }
                let mut q = rotation(turn[i]);
                if eye {
                    q = Quat::angle_axis(self.yaw, Vec3::new(0.0, 1.0, 0.0))
                        * Quat::angle_axis(-self.pitch, Vec3::new(1.0, 0.0, 0.0))
                        * q;
                }
                let turned = Mat34::from_trs(Vec3::ZERO, q, Vec3::new(1.0, 1.0, 1.0));
                let mut back = Mat34::IDENTITY;
                for k in 0..3 {
                    for c in 0..3 {
                        back.m[k][c] = to.m[c][k];
                    }
                }
                let mut l = to.mul(&turned).mul(&back);
                let m = to.transform_dir(shift[i]) * rd_f32(r, 40);
                (l.m[0][3], l.m[1][3], l.m[2][3]) = (m.x, m.y, m.z);
                local[i] = Some(l);
                changed[i] = true;
            }
            if parent[i] != NO_PARENT && changed[parent[i] as usize] {
                changed[i] = true;
            }
        }
        // Children of a turned joint follow it: make them relative to their
        // parents (children first, while the parents are still where they
        // were), then rebuild from the top.
        let under = |i: usize, changed: &[bool]| {
            (parent[i] != NO_PARENT && changed[parent[i] as usize])
                .then(|| joint[parent[i] as usize])
        };
        for i in (0..n).rev() {
            if let Some(p) = under(i, &changed)
                && let Some(inv) = affine_inverse(&joints[p])
            {
                joints[joint[i]] = inv.mul(&joints[joint[i]]);
            }
        }
        for i in 0..n {
            // (A flat parent could not be left: its children stay put.)
            if let Some(p) = under(i, &changed)
                && affine_inverse(&joints[p]).is_some()
            {
                joints[joint[i]] = joints[p].mul(&joints[joint[i]]);
            }
            if let Some(l) = &local[i] {
                joints[joint[i]] = joints[joint[i]].mul(l);
            }
        }
        true
    }

    /// A console build turns no joint.
    #[cfg(any(target_os = "none", target_os = "horizon"))]
    pub fn apply(&self, _rig: &FaceRig<'_>, _joints: &mut [Mat34]) -> bool {
        false
    }

    /// The strongest expression that has a drawing in `cells`, past
    /// [`CELL_ON`].
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    #[inline(never)]
    fn strongest(&self, cells: &[u8]) -> Option<SpriteId> {
        let mut best = (CELL_ON, None);
        for r in cells.as_chunks::<CELL_BYTES>().0.iter() {
            let id = ExprId(rd_u32(r, 0));
            // The blinks are the closed eyes' business.
            if id == Expr::BLINK_L || id == Expr::BLINK_R {
                continue;
            }
            let w = self.weight(id);
            if w >= best.0 && (best.1.is_none() || w > best.0) {
                best = (w, Some(SpriteId(rd_u32(r, 4))));
            }
        }
        best.1
    }

    /// The eyes' drawing now: closed eyes first (`blink`; a wink wants
    /// `blink_l`/`blink_r`), then the strongest expression, then where they
    /// look (`look_l`, `look_r`, `look_u`, `look_d`), then `neutral`.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn cell_eyes(&self, rig: &FaceRig<'_>) -> Option<SpriteId> {
        let shut = [Expr::BLINK_L, Expr::BLINK_R].map(|b| self.closed(b) >= BLINK_ON);
        let lid = match shut {
            [true, true] => rig.eye_cell(const { ExprId::from_name("blink") }),
            [true, false] => rig.eye_cell(Expr::BLINK_L),
            [false, true] => rig.eye_cell(Expr::BLINK_R),
            _ => None,
        };
        lid.or_else(|| self.strongest(rig.eyes))
            .or_else(|| self.looking(rig))
            .or_else(|| rig.eye_cell(NEUTRAL))
    }

    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    fn looking(&self, rig: &FaceRig<'_>) -> Option<SpriteId> {
        let (ly, lp) = rig.gaze_limits();
        // Toward the character's own left.
        let yaw = if rig.flags & MIRRORED != 0 {
            -self.yaw
        } else {
            self.yaw
        };
        let side = if yaw > ly * LOOK_ON {
            const { ExprId::from_name("look_l") }
        } else if yaw < -ly * LOOK_ON {
            const { ExprId::from_name("look_r") }
        } else if self.pitch > lp * LOOK_ON {
            const { ExprId::from_name("look_u") }
        } else if self.pitch < -lp * LOOK_ON {
            const { ExprId::from_name("look_d") }
        } else {
            return None;
        };
        rig.eye_cell(side)
    }

    /// The mouth's drawing now: the strongest vowel or expression, else
    /// `neutral`.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn cell_mouth(&self, rig: &FaceRig<'_>) -> Option<SpriteId> {
        self.strongest(rig.mouth)
            .or_else(|| rig.mouth_cell(NEUTRAL))
    }
}

/// `open` with a blink of `closed` closedness `b`: its part along `closed`
/// never passes it, and at 1 it is `closed`.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn toward_closed(mut open: Vec3, closed: Vec3, b: f32) -> Vec3 {
    let len = closed.dot(closed);
    if len > 1.0e-12 {
        let t = open.dot(closed) / len;
        if t > 1.0 {
            open += closed * (1.0 - t);
        }
    }
    if b >= 1.0 {
        closed
    } else {
        open + (closed - open) * b
    }
}

/// An entry record's joint slot, turn and move.
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn entry(r: &[u8]) -> (usize, Vec3, Vec3) {
    let v = |at: usize| Vec3::new(rd_f32(r, at), rd_f32(r, at + 4), rd_f32(r, at + 8));
    (r[0] as usize, v(4), v(16))
}

/// The rotation of a rotation vector (radians).
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
fn rotation(v: Vec3) -> Quat {
    let angle = sqrt(v.dot(v));
    if angle > 1.0e-7 {
        Quat::angle_axis(angle, v * (1.0 / angle))
    } else {
        Quat::IDENTITY
    }
}

/// The cell of a face at rest.
const NEUTRAL: ExprId = ExprId::from_name("neutral");

/// Whether a face at `at` (world) is past the rig's distance from the camera.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn far(eye: Option<Vec3>, rig: &FaceRig<'_>, at: Vec3) -> bool {
    eye.is_some_and(|eye| {
        let d = at - eye;
        d.dot(d) > rig.distance * rig.distance
    })
}

/// [`Renderer::pose_face`].
#[cfg(not(any(target_os = "none", target_os = "horizon")))]
pub(crate) fn pose_face<R: Renderer + ?Sized>(
    r: &mut R,
    model: ModelId,
    anim: Option<AnimRef>,
    world: &Mat34,
    rig: &FaceRig<'_>,
    face: &Face,
) -> Option<AnimRef> {
    let tier = r.caps().face_tier;
    if tier != FaceTier::Joints
        || far(
            r.camera_eye(),
            rig,
            world.transform_point(rig.head_position()),
        )
    {
        return anim;
    }
    let mut joints = [Mat34::IDENTITY; crate::render3d::POSE_JOINTS];
    let n = crate::render::posed_joints(r, model, anim, &mut joints);
    if n == 0 || !face.apply(rig, &mut joints[..n]) {
        return anim;
    }
    r.push_joint_pose(model, &joints[..n], None).or(anim)
}

/// The eyes' and the mouth's drawings of a face seen from `eye`, and where its
/// plates go. (Apart from the draws, which every backend compiles again.)
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
#[inline(never)]
fn cells_at(
    eye: Option<Vec3>,
    head_world: &Mat34,
    rig: &FaceRig<'_>,
    face: &Face,
) -> ([Option<SpriteId>; 2], Mat34) {
    let at = Vec3::new(head_world.m[0][3], head_world.m[1][3], head_world.m[2][3]);
    let cells = if far(eye, rig, at) {
        [rig.eye_cell(NEUTRAL), rig.mouth_cell(NEUTRAL)]
    } else {
        [face.cell_eyes(rig), face.cell_mouth(rig)]
    };
    // The plates are modeled where they are on the character.
    (cells, head_world.mul(&rig.head_inverse))
}

/// [`Renderer::draw_face_cells`].
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_face_cells<R: Renderer + ?Sized>(
    r: &mut R,
    eyes: ModelId,
    mouth: ModelId,
    head_world: &Mat34,
    rig: &FaceRig<'_>,
    face: &Face,
    params: &ModelParams,
) {
    let caps: &Caps = r.caps();
    if caps.face_tier != FaceTier::Cells {
        return;
    }
    let (cells, place) = cells_at(r.camera_eye(), head_world, rig, face);
    for (model, cell) in [eyes, mouth].into_iter().zip(cells) {
        if cell.is_some() {
            let params = ModelParams {
                texture: cell,
                ..*params
            };
            r.draw_model_matrix(model, &place, Material::VertexLit, &params);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_parse_as_written() {
        let joy = (Expr::JOY, 0.7, 0.2);
        assert_eq!(parse_event("face:joy:0.7:0.2"), Some(joy));
        assert_eq!(parse_event("face:joy:1"), Some((Expr::JOY, 1.0, 0.0)));
        assert_eq!(parse_event("face:joy:3").map(|e| e.1), Some(1.0));
        for bad in [
            "sfx:x",
            "face:",
            "face:joy",
            "face::1",
            "face:joy:x",
            "face:joy:1:2:3",
            "face:joy:-1",
            "face:joy:1e3",
            "face:joy:.",
        ] {
            assert_eq!(parse_event(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_blink_never_passes_the_closed_pose() {
        let c = Vec3::new(0.6, 0.0, 0.0);
        // Open, halfway and closed.
        assert_eq!(toward_closed(Vec3::ZERO, c, 0.0), Vec3::ZERO);
        assert_eq!(toward_closed(Vec3::ZERO, c, 1.0), c);
        // A squint past closed stops at closed, at any blink.
        for b in [0.0, 0.3, 1.0] {
            let v = toward_closed(Vec3::new(2.0, 0.0, 0.0), c, b);
            assert!(v.x <= c.x + 1e-6, "{b}: {v:?}");
        }
        // Closed stays closed under a surprise.
        assert_eq!(toward_closed(Vec3::new(-1.0, 0.3, 0.0), c, 1.0), c);
    }

    #[test]
    fn the_affine_inverse_undoes() {
        let m = Mat34::from_rotation_scale_translation(
            Vec3::new(0.3, -0.7, 1.1),
            Vec3::new(2.0, 0.5, 1.5),
            Vec3::new(1.0, 2.0, 3.0),
        );
        let p = m.mul(&affine_inverse(&m).unwrap());
        for (a, b) in
            p.m.as_flattened()
                .iter()
                .zip(Mat34::IDENTITY.m.as_flattened())
        {
            assert!((a - b).abs() < 1e-5, "{p:?}");
        }
        assert!(affine_inverse(&Mat34 { m: [[0.0; 4]; 3] }).is_none());
    }
}
