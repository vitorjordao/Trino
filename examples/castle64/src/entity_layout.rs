//! The `entity layout` self-test step: what an entity's memory layout costs
//! a gameplay system, the same code and clock on every target. It is the
//! measurement behind the question "static SoA tables in `trino_core`?"
//! (an ECS-style `table!`): report only, never gated.
//!
//! One deterministic workload runs over [`COUNTS`] entities (one in eight
//! dead) in three layouts ([`LAYOUTS`]):
//!
//! - `store`: the engine's [`EntityStore`], each slot a whole [`Entity`]
//!   (position = its matrix's translation), and the game's own data in a
//!   side array indexed by `Entity::user` (the way the module docs tell a
//!   game to hold its logic: "keyed by `user`");
//! - `aos`: a lean game struct per entity ([`Actor`], 64 bytes: the size of
//!   Solid Eleven's `Player`, castle64's `EnemyState` grown by the cold
//!   fields a real game keeps), in one array;
//! - `soa`: the same fields as columns with an alive mask (what a `table!`
//!   macro would generate).
//!
//! Per frame the system integrates velocity with gravity, clamps to the
//! ground, wraps the arena, and counts a timer down (a hop when it ends);
//! a query counts the entities within a radius of a moving point and finds
//! the nearest. The step also copies the whole state (a rollback snapshot,
//! as `snapshot::save_raw` does) and hashes it field by field with
//! [`StateHasher`]. "Cold" figures flush the data cache before every frame
//! (a sweep over [`EVICT_BYTES`], twice the N64's 8 KB D-cache), as the
//! rest of a game's frame would, minus the sweep alone.
//!
//! The three layouts must give the same hash ([`HASHES`] per count, the PC's
//! value: `xtask/tests/entity_layout.rs`). Each cell's memory is lent by the
//! host ([`Scratch`]) and freed before the next, so nothing stays on the
//! N64's heap; a count the host can't spare is reported `skipped=heap`
//! (only [`COUNTS`]' last may be).
//!
//! The step runs in [`crate::selftest::anim_steps`] behind the crate's
//! `entity-layout` feature: the PC (xtask's tests) and the Web host turn it
//! on. The N64's default ROM leaves it out (its ~26 KB of code cost the base
//! console's self-test the heap block its golden frame needs), and so does
//! the 3DS's (it has never run in Azahar). Measure the N64 with
//! `TRINO_N64_ENTITY_LAYOUT=1 cargo xtask test n64 --expansion-pak on`: the
//! CPU and RDRAM are the same on both tiers, and `test n64` tables the
//! `TRINO_ENTITY_COST:` lines (`perf::entity_report`). The 3DS:
//! `TRINO_3DS_ENTITY_LAYOUT=1 cargo xtask test 3ds`. Results: ADR 0049.

use core::mem::{MaybeUninit, align_of, size_of, size_of_val};

use trino_core::{Entity, EntityId, EntityStore, Platform, StateHasher, TextBuf, Vec3};

/// Entity counts: a football match, a busy level, a crowd.
pub const COUNTS: [usize; 3] = [22, 128, 512];
/// The layouts, in [`EntityCost::cells`]' order.
pub const LAYOUTS: [&str; 3] = ["store", "aos", "soa"];
/// The workload's hash per count (state after the updates, every query's
/// answer), the same in every layout and on every target.
pub const HASHES: [u32; 3] = [0xcdc6_1965, 0xad4b_4ec1, 0x9513_3c8c];
/// Entity-frames a cell's update and query run (frames = this / count).
const WORK: u32 = 32_768;
/// The cache flush before a cold frame: twice the N64's D-cache.
pub const EVICT_BYTES: usize = 16 * 1024;
/// Shortest span a timing may total (more rounds until it does), so a
/// coarse clock (the browsers' 5–100 µs) still reads within a percent.
pub const MIN_US: u64 = 20_000;
/// Alive-mask words of the SoA layout (512 entities).
const MASK_WORDS: usize = 16;

const DT: f32 = 1.0 / 64.0;
const G_DT: f32 = 9.75 / 64.0;
const HOP: f32 = 4.5;
const HALF_SPAN: f32 = 64.0;
const RADIUS2: f32 = 100.0;

/// One game-side entity: hot fields first, then the cold ones a game keeps
/// beside them.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
#[repr(C)]
pub struct Actor {
    pub pos: Vec3,
    pub vel: Vec3,
    pub timer: u16,
    pub state: u8,
    pub alive: bool,
    pub yaw: f32,
    pub target: Vec3,
    pub attrs: [u8; 8],
    pub hp: u16,
    pub kind: u8,
    pub flags: u8,
    pub db: u16,
    pub generation: u16,
    pub score: u32,
}

/// The `store` layout's game-side data: an [`Actor`] without what the
/// store keeps (the position in the matrix, the alive flag and the
/// generation in its slots).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    pub vel: Vec3,
    pub timer: u16,
    pub state: u8,
    pub kind: u8,
    pub yaw: f32,
    pub target: Vec3,
    pub attrs: [u8; 8],
    pub hp: u16,
    pub flags: u8,
    pub db: u16,
    pub score: u32,
}

/// One (layout, count) cell. Times are µs ×100 (two decimals) per frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Cost {
    /// False when the host could not lend the memory.
    pub ran: bool,
    pub n: u32,
    /// Frames the update and the query ran per round.
    pub frames: u32,
    /// `size_of` the whole state (what a snapshot copies).
    pub bytes: u32,
    pub update_cus: u32,
    pub update_cold_cus: u32,
    pub query_cus: u32,
    pub query_cold_cus: u32,
    /// One copy of the whole state.
    pub snapshot_cus: u32,
    /// One field-by-field `StateHasher` pass.
    pub hash_cus: u32,
    /// The cache flush alone (subtracted from the cold figures).
    pub evict_cus: u32,
    pub hash: u32,
}

/// What the step measured: `cells[count][layout]`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EntityCost {
    pub cells: [[Cost; 3]; 3],
}

/// What a host runs with the memory it lends: the memory and the platform.
pub type ScratchFn<'a> = dyn FnMut(&mut [MaybeUninit<u8>], &mut dyn Platform) + 'a;

/// Memory for one cell, lent by the host and freed when `f` returns;
/// `false` when the host can't spare `bytes`.
pub trait Scratch {
    fn with_scratch(&mut self, bytes: usize, f: &mut ScratchFn<'_>) -> bool;
}

/// The self-test hosts' [`crate::selftest::GroupHost::with_scratch`].
pub struct Lend<'a>(pub &'a mut dyn crate::selftest::GroupHost);

impl Scratch for Lend<'_> {
    fn with_scratch(&mut self, bytes: usize, f: &mut ScratchFn<'_>) -> bool {
        self.0.with_scratch(bytes, f)
    }
}

/// The logical entity `i`: integers turned into floats, so every target
/// starts from the same bits.
fn seed(i: usize) -> Actor {
    let k = i as u32;
    Actor {
        pos: Vec3::new(
            ((k * 37) % 128) as f32 - 64.0,
            (k % 7) as f32,
            ((k * 59) % 128) as f32 - 64.0,
        ),
        vel: Vec3::new(
            ((k * 13) % 9) as f32 * 0.5 - 2.0,
            0.0,
            ((k * 7) % 11) as f32 * 0.5 - 2.5,
        ),
        timer: ((k * 11) % 90) as u16,
        state: (k % 3) as u8,
        alive: i % 8 != 5,
        yaw: (k % 360) as f32,
        target: Vec3::new((k % 17) as f32, 0.0, (k % 23) as f32),
        attrs: [
            k as u8,
            (k >> 1) as u8,
            (k * 3) as u8,
            (k * 5) as u8,
            7,
            11,
            (k ^ 0x5a) as u8,
            (k >> 3) as u8,
        ],
        hp: 100 + (k % 50) as u16,
        kind: (k % 5) as u8,
        flags: (k % 4) as u8,
        db: k as u16,
        generation: 0,
        score: k * 10,
    }
}

/// The system's math, the same in every layout.
#[inline(always)]
fn step(i: usize, p: &mut Vec3, v: &mut Vec3, timer: &mut u16, state: &mut u8) {
    v.y -= G_DT;
    p.x += v.x * DT;
    p.y += v.y * DT;
    p.z += v.z * DT;
    if p.y < 0.0 {
        p.y = 0.0;
        v.y = 0.0;
    }
    if p.x > HALF_SPAN {
        p.x -= 2.0 * HALF_SPAN;
    } else if p.x < -HALF_SPAN {
        p.x += 2.0 * HALF_SPAN;
    }
    if p.z > HALF_SPAN {
        p.z -= 2.0 * HALF_SPAN;
    } else if p.z < -HALF_SPAN {
        p.z += 2.0 * HALF_SPAN;
    }
    if *timer == 0 {
        *timer = 20 + (i % 50) as u16;
        v.y = HOP;
        *state = if *state >= 2 { 0 } else { *state + 1 };
    } else {
        *timer -= 1;
    }
}

/// The query's point at frame `f`.
#[inline(always)]
fn probe(f: u32) -> Vec3 {
    Vec3::new(
        ((f * 29) % 97) as f32 - 48.0,
        0.5,
        ((f * 53) % 89) as f32 - 44.0,
    )
}

#[inline(always)]
fn d2(a: Vec3, b: Vec3) -> f32 {
    let (dx, dy, dz) = (a.x - b.x, a.y - b.y, a.z - b.z);
    dx * dx + dy * dy + dz * dz
}

/// The count within the radius and the nearest index, as one word.
#[inline(always)]
fn answer(count: u32, nearest: u32) -> u32 {
    count | nearest << 16
}

/// One entity's gameplay fields, in one order for every layout.
macro_rules! hash_actor {
    ($h:expr, $i:expr, $pos:expr, $vel:expr, $timer:expr, $state:expr, $yaw:expr,
     $target:expr, $attrs:expr, $hp:expr, $kind:expr, $flags:expr, $score:expr) => {
        $h.u16($i as u16)
            .vec3($pos)
            .vec3($vel)
            .u16($timer)
            .u8($state)
            .f32($yaw)
            .vec3($target)
            .bytes($attrs)
            .u16($hp)
            .u8($kind)
            .u8($flags)
            .u32($score)
    };
}

fn fold(h: StateHasher) -> u32 {
    let v = h.value();
    (v ^ (v >> 32)) as u32
}

/// What the measuring loop asks of a layout.
trait Layout {
    /// One frame of the system.
    fn update(&mut self);
    /// Frame `f`'s query.
    fn query(&self, f: u32) -> u32;
    /// The whole state, field by field.
    fn hash(&self) -> u32;
}

/// Written into the host's memory in place (a 512-slot store is far bigger
/// than the N64's stack).
trait Seed: Layout + Sized {
    /// # Safety
    /// `p` valid for writes and aligned for `Self`.
    unsafe fn seed_in(p: *mut Self);
}

// ---- store ----------------------------------------------------------------

#[repr(C)]
pub struct StoreWorld<const N: usize> {
    pub store: EntityStore<N>,
    pub motion: [Motion; N],
}

#[inline(never)]
fn store_update<const N: usize>(store: &mut EntityStore<N>, motion: &mut [Motion]) {
    for (_, e) in store.iter_mut() {
        let i = e.user as usize;
        let m = &mut motion[i];
        let mut p = e.position();
        step(i, &mut p, &mut m.vel, &mut m.timer, &mut m.state);
        e.set_position(p);
    }
}

#[inline(never)]
fn store_query<const N: usize>(store: &EntityStore<N>, f: u32) -> u32 {
    let q = probe(f);
    let (mut count, mut best, mut at) = (0u32, f32::MAX, 0xffffu32);
    for (id, e) in store.iter() {
        let d = d2(e.position(), q);
        if d < RADIUS2 {
            count += 1;
        }
        if d < best {
            best = d;
            at = id.index() as u32;
        }
    }
    answer(count, at)
}

#[inline(never)]
fn store_hash<const N: usize>(store: &EntityStore<N>, motion: &[Motion]) -> u32 {
    let mut h = StateHasher::new();
    for (id, e) in store.iter() {
        let m = &motion[e.user as usize];
        hash_actor!(
            h,
            id.index(),
            e.position(),
            m.vel,
            m.timer,
            m.state,
            m.yaw,
            m.target,
            &m.attrs,
            m.hp,
            m.kind,
            m.flags,
            m.score
        );
    }
    fold(h)
}

impl<const N: usize> Layout for StoreWorld<N> {
    fn update(&mut self) {
        store_update(&mut self.store, &mut self.motion);
    }
    fn query(&self, f: u32) -> u32 {
        store_query(&self.store, f)
    }
    fn hash(&self) -> u32 {
        store_hash(&self.store, &self.motion)
    }
}

impl<const N: usize> Seed for StoreWorld<N> {
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    unsafe fn seed_in(p: *mut Self) {
        // SAFETY: the caller's contract; a zeroed `Motion` is valid.
        let w = unsafe {
            EntityStore::write_new(core::ptr::addr_of_mut!((*p).store));
            core::ptr::addr_of_mut!((*p).motion).write_bytes(0, 1);
            &mut *p
        };
        let mut dead = [EntityId::NONE; N];
        let mut deaths = 0;
        for i in 0..N {
            let a = seed(i);
            let mut e = Entity {
                name: "actor",
                user: i as u32,
                ..Entity::EMPTY
            };
            e.set_position(a.pos);
            let Some(id) = w.store.spawn(e) else { break };
            w.motion[i] = Motion {
                vel: a.vel,
                timer: a.timer,
                state: a.state,
                kind: a.kind,
                yaw: a.yaw,
                target: a.target,
                attrs: a.attrs,
                hp: a.hp,
                flags: a.flags,
                db: a.db,
                score: a.score,
            };
            if !a.alive {
                dead[deaths] = id;
                deaths += 1;
            }
        }
        for id in &dead[..deaths] {
            w.store.despawn(*id);
        }
    }
}

// ---- aos ------------------------------------------------------------------

#[repr(C)]
pub struct AosWorld<const N: usize> {
    pub actors: [Actor; N],
}

#[inline(never)]
fn aos_update(actors: &mut [Actor]) {
    for (i, a) in actors.iter_mut().enumerate() {
        if a.alive {
            step(i, &mut a.pos, &mut a.vel, &mut a.timer, &mut a.state);
        }
    }
}

#[inline(never)]
fn aos_query(actors: &[Actor], f: u32) -> u32 {
    let q = probe(f);
    let (mut count, mut best, mut at) = (0u32, f32::MAX, 0xffffu32);
    for (i, a) in actors.iter().enumerate() {
        if !a.alive {
            continue;
        }
        let d = d2(a.pos, q);
        if d < RADIUS2 {
            count += 1;
        }
        if d < best {
            best = d;
            at = i as u32;
        }
    }
    answer(count, at)
}

#[inline(never)]
fn aos_hash(actors: &[Actor]) -> u32 {
    let mut h = StateHasher::new();
    for (i, a) in actors.iter().enumerate() {
        if a.alive {
            hash_actor!(
                h, i, a.pos, a.vel, a.timer, a.state, a.yaw, a.target, &a.attrs, a.hp, a.kind,
                a.flags, a.score
            );
        }
    }
    fold(h)
}

impl<const N: usize> Layout for AosWorld<N> {
    fn update(&mut self) {
        aos_update(&mut self.actors);
    }
    fn query(&self, f: u32) -> u32 {
        aos_query(&self.actors, f)
    }
    fn hash(&self) -> u32 {
        aos_hash(&self.actors)
    }
}

impl<const N: usize> Seed for AosWorld<N> {
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    unsafe fn seed_in(p: *mut Self) {
        // SAFETY: the caller's contract; a zeroed `Actor` is valid.
        let w = unsafe {
            p.write_bytes(0, 1);
            &mut *p
        };
        for (i, a) in w.actors.iter_mut().enumerate() {
            *a = seed(i);
        }
    }
}

// ---- soa ------------------------------------------------------------------

#[repr(C)]
pub struct SoaWorld<const N: usize> {
    pub alive: [u32; MASK_WORDS],
    pub pos: [Vec3; N],
    pub vel: [Vec3; N],
    pub timer: [u16; N],
    pub state: [u8; N],
    pub kind: [u8; N],
    pub flags: [u8; N],
    pub yaw: [f32; N],
    pub target: [Vec3; N],
    pub attrs: [[u8; 8]; N],
    pub hp: [u16; N],
    pub db: [u16; N],
    pub generation: [u16; N],
    pub score: [u32; N],
}

#[inline(always)]
fn live(mask: &[u32], i: usize) -> bool {
    mask[i >> 5] & (1 << (i & 31)) != 0
}

/// The columns the hash reads (a table's row view, without generics).
struct SoaRef<'a> {
    alive: &'a [u32],
    pos: &'a [Vec3],
    vel: &'a [Vec3],
    timer: &'a [u16],
    state: &'a [u8],
    kind: &'a [u8],
    flags: &'a [u8],
    yaw: &'a [f32],
    target: &'a [Vec3],
    attrs: &'a [[u8; 8]],
    hp: &'a [u16],
    score: &'a [u32],
}

#[inline(never)]
fn soa_update(
    alive: &[u32],
    pos: &mut [Vec3],
    vel: &mut [Vec3],
    timer: &mut [u16],
    state: &mut [u8],
) {
    let n = pos.len();
    let (vel, timer, state) = (&mut vel[..n], &mut timer[..n], &mut state[..n]);
    for i in 0..n {
        if live(alive, i) {
            step(i, &mut pos[i], &mut vel[i], &mut timer[i], &mut state[i]);
        }
    }
}

#[inline(never)]
fn soa_query(alive: &[u32], pos: &[Vec3], f: u32) -> u32 {
    let q = probe(f);
    let (mut count, mut best, mut at) = (0u32, f32::MAX, 0xffffu32);
    for (i, p) in pos.iter().enumerate() {
        if !live(alive, i) {
            continue;
        }
        let d = d2(*p, q);
        if d < RADIUS2 {
            count += 1;
        }
        if d < best {
            best = d;
            at = i as u32;
        }
    }
    answer(count, at)
}

#[inline(never)]
fn soa_hash(c: SoaRef) -> u32 {
    let n = c.pos.len();
    let mut h = StateHasher::new();
    for i in 0..n {
        if live(c.alive, i) {
            hash_actor!(
                h,
                i,
                c.pos[i],
                c.vel[i],
                c.timer[i],
                c.state[i],
                c.yaw[i],
                c.target[i],
                &c.attrs[i],
                c.hp[i],
                c.kind[i],
                c.flags[i],
                c.score[i]
            );
        }
    }
    fold(h)
}

impl<const N: usize> Layout for SoaWorld<N> {
    fn update(&mut self) {
        soa_update(
            &self.alive,
            &mut self.pos,
            &mut self.vel,
            &mut self.timer,
            &mut self.state,
        );
    }
    fn query(&self, f: u32) -> u32 {
        soa_query(&self.alive, &self.pos, f)
    }
    fn hash(&self) -> u32 {
        soa_hash(SoaRef {
            alive: &self.alive,
            pos: &self.pos,
            vel: &self.vel,
            timer: &self.timer,
            state: &self.state,
            kind: &self.kind,
            flags: &self.flags,
            yaw: &self.yaw,
            target: &self.target,
            attrs: &self.attrs,
            hp: &self.hp,
            score: &self.score,
        })
    }
}

impl<const N: usize> Seed for SoaWorld<N> {
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    unsafe fn seed_in(p: *mut Self) {
        // SAFETY: the caller's contract; zeroed columns are valid.
        let w = unsafe {
            p.write_bytes(0, 1);
            &mut *p
        };
        for i in 0..N {
            let a = seed(i);
            if a.alive {
                w.alive[i >> 5] |= 1 << (i & 31);
            }
            w.pos[i] = a.pos;
            w.vel[i] = a.vel;
            w.timer[i] = a.timer;
            w.state[i] = a.state;
            w.kind[i] = a.kind;
            w.flags[i] = a.flags;
            w.yaw[i] = a.yaw;
            w.target[i] = a.target;
            w.attrs[i] = a.attrs;
            w.hp[i] = a.hp;
            w.db[i] = a.db;
            w.generation[i] = a.generation;
            w.score[i] = a.score;
        }
    }
}

// ---- the measuring loop ---------------------------------------------------

/// Rounds of `body` (which returns the µs it timed) until they total
/// `min_us`: (total µs, rounds). Stops early on a clock that never moves.
fn rounds(min_us: u64, body: &mut dyn FnMut(u32) -> u64) -> (u64, u32) {
    let (mut total, mut r) = (0u64, 0u32);
    loop {
        total += body(r);
        r += 1;
        if total >= min_us || r >= 1 << 20 || (total == 0 && r >= 16) {
            return (total, r);
        }
    }
}

/// µs ×100 per unit.
fn cus(total_us: u64, units: u64) -> u32 {
    (total_us * 100 / units.max(1)) as u32
}

/// Reads one word per 16-byte line of `evict`: the N64's D-cache (8 KB,
/// direct-mapped, 16-byte lines) holds none of what it held before.
#[inline(never)]
fn sweep(evict: &[u32]) {
    let e = core::hint::black_box(evict);
    let mut s = 0u32;
    for w in e.iter().step_by(4) {
        s = s.wrapping_add(*w);
    }
    core::hint::black_box(s);
}

/// One cell: `w` seeded, `shot` as big as it, `evict` the flush buffer.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn run_cell(
    platform: &mut dyn Platform,
    w: &mut dyn Layout,
    shot: *mut u8,
    evict: &[u32],
    n: usize,
    min_us: u64,
) -> Cost {
    let bytes = size_of_val(w);
    let frames = (WORK / n as u32).max(16);
    let reps = (frames / 4).max(8);
    let now = |p: &dyn Platform| p.now_micros();
    // SAFETY (every copy below): `shot` holds `bytes` bytes apart from `w`,
    // and the state is plain data.
    let copy_out = |w: &dyn Layout| unsafe {
        core::ptr::copy_nonoverlapping(w as *const dyn Layout as *const u8, shot, bytes);
    };
    let restore = |w: &mut dyn Layout| unsafe {
        core::ptr::copy_nonoverlapping(shot, w as *mut dyn Layout as *mut u8, bytes);
    };

    // The snapshot (it also leaves the initial state in `shot`).
    let (snap_us, snap_r) = rounds(min_us, &mut |_| {
        let t0 = now(platform);
        for _ in 0..reps {
            copy_out(w);
            core::hint::black_box(shot);
        }
        now(platform).saturating_sub(t0)
    });

    // The update from the initial state, warm then cold (the state after a
    // round is the same in every round).
    let (up_us, up_r) = rounds(min_us, &mut |r| {
        if r > 0 {
            restore(w);
        }
        let t0 = now(platform);
        for _ in 0..frames {
            w.update();
        }
        now(platform).saturating_sub(t0)
    });
    let state_hash = w.hash();
    let (cold_us, cold_r) = rounds(min_us, &mut |_| {
        restore(w);
        let t0 = now(platform);
        for _ in 0..frames {
            sweep(evict);
            w.update();
        }
        now(platform).saturating_sub(t0)
    });
    let (ev_us, ev_r) = rounds(min_us, &mut |_| {
        let t0 = now(platform);
        for _ in 0..frames {
            sweep(evict);
        }
        now(platform).saturating_sub(t0)
    });
    let after_cold = w.hash();

    // The queries over the final state.
    let mut answers = 0u32;
    let query = |w: &dyn Layout, cold: bool| -> u32 {
        let mut a = 0x811c_9dc5u32;
        for f in 0..frames {
            if cold {
                sweep(evict);
            }
            a = (a ^ w.query(f)).wrapping_mul(0x0100_0193);
        }
        a
    };
    let mut agree = true;
    let (q_us, q_r) = rounds(min_us, &mut |r| {
        let t0 = now(platform);
        let a = query(w, false);
        let t = now(platform).saturating_sub(t0);
        if r == 0 {
            answers = a;
        }
        agree &= a == answers;
        t
    });
    let (qc_us, qc_r) = rounds(min_us, &mut |_| {
        let t0 = now(platform);
        agree &= query(w, true) == answers;
        now(platform).saturating_sub(t0)
    });

    // The state hash.
    let (h_us, h_r) = rounds(min_us, &mut |_| {
        let t0 = now(platform);
        for _ in 0..reps {
            core::hint::black_box(w.hash());
        }
        now(platform).saturating_sub(t0)
    });

    let per_frame = |us: u64, r: u32| cus(us, r as u64 * frames as u64);
    let evict_cus = per_frame(ev_us, ev_r);
    let mut h = StateHasher::new();
    h.u32(state_hash).u32(answers);
    Cost {
        ran: true,
        n: n as u32,
        frames,
        bytes: bytes as u32,
        update_cus: per_frame(up_us, up_r),
        update_cold_cus: per_frame(cold_us, cold_r).saturating_sub(evict_cus),
        query_cus: per_frame(q_us, q_r),
        query_cold_cus: per_frame(qc_us, qc_r).saturating_sub(evict_cus),
        snapshot_cus: cus(snap_us, snap_r as u64 * reps as u64),
        hash_cus: cus(h_us, h_r as u64 * reps as u64),
        evict_cus,
        // A cold run that ended elsewhere, or a query that answered
        // differently, is a broken measurement: its hash can't match.
        hash: if after_cold == state_hash && agree {
            fold(h)
        } else {
            0
        },
    }
}

/// A layout's type, erased: its size, alignment and in-place seeding (one
/// copy of the cell code for the nine (layout, count) types).
#[derive(Clone, Copy)]
struct Kind {
    size: usize,
    align: usize,
    seed: unsafe fn(*mut u8) -> *mut dyn Layout,
}

/// `W` seeded at `p`.
///
/// # Safety
/// `p` valid for writes and aligned for `W`.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
unsafe fn seeded<W: Seed + 'static>(p: *mut u8) -> *mut dyn Layout {
    let p = p as *mut W;
    // SAFETY: the caller's contract.
    unsafe { W::seed_in(p) };
    p
}

const fn kind<W: Seed + 'static>() -> Kind {
    let align = align_of::<W>();
    Kind {
        size: size_of::<W>(),
        align: if align > 16 { align } else { 16 },
        seed: seeded::<W>,
    }
}

/// Every cell, `[count][layout]`.
const KINDS: [[Kind; 3]; 3] = {
    const fn row<const N: usize>() -> [Kind; 3] {
        [
            kind::<StoreWorld<N>>(),
            kind::<AosWorld<N>>(),
            kind::<SoaWorld<N>>(),
        ]
    }
    [
        row::<{ COUNTS[0] }>(),
        row::<{ COUNTS[1] }>(),
        row::<{ COUNTS[2] }>(),
    ]
};

/// One cell in the host's memory: the state, its snapshot, the flush.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn cell(host: &mut dyn Scratch, n: usize, k: Kind, min_us: u64) -> Cost {
    let Kind { size, align, seed } = k;
    let need = 2 * size + EVICT_BYTES + 2 * align;
    let mut cost = Cost {
        n: n as u32,
        bytes: size as u32,
        ..Cost::default()
    };
    host.with_scratch(need, &mut |mem, platform| {
        let base = mem.as_mut_ptr() as *mut u8;
        let start = (base as usize).next_multiple_of(align) - base as usize;
        let evict_at = (start + 2 * size).next_multiple_of(align);
        if evict_at + EVICT_BYTES > mem.len() {
            return;
        }
        // SAFETY: `start..start + size` (the state), `start + size..` (the
        // snapshot) and `evict_at..evict_at + EVICT_BYTES` lie in `mem`,
        // apart and aligned.
        let (w, shot, evict) = unsafe {
            let w = seed(base.add(start));
            let e = base.add(evict_at) as *mut u32;
            e.write_bytes(0x5a, EVICT_BYTES / 4);
            (
                &mut *w,
                base.add(start + size),
                core::slice::from_raw_parts(e as *const u32, EVICT_BYTES / 4),
            )
        };
        cost = run_cell(platform, w, shot, evict, n, min_us);
    });
    cost
}

/// The step without the pinned hashes (the PC test prints them): every
/// layout that ran agrees, and every count but the last ran.
#[inline(never)]
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn measure(host: &mut dyn Scratch, min_us: u64) -> Result<EntityCost, &'static str> {
    let mut c = EntityCost::default();
    for (k, kinds) in KINDS.iter().enumerate() {
        for (l, kind) in kinds.iter().enumerate() {
            c.cells[k][l] = cell(host, COUNTS[k], *kind, min_us);
        }
    }
    for (k, row) in c.cells.iter().enumerate() {
        if k + 1 < COUNTS.len() && row.iter().any(|v| !v.ran) {
            return Err("entity layout: the host could not lend a cell's memory");
        }
        let mut ran = row.iter().filter(|v| v.ran);
        if let Some(first) = ran.next()
            && (first.hash == 0 || ran.any(|v| v.hash != first.hash))
        {
            return Err("entity layout: the layouts ran different workloads");
        }
    }
    Ok(c)
}

/// The `entity layout` step: [`measure`] (unless the host lends no memory)
/// and its hashes against the PC's.
pub fn run(host: &mut dyn Scratch) -> Result<EntityCost, &'static str> {
    let c = measure(host, MIN_US)?;
    for (row, want) in c.cells.iter().zip(HASHES) {
        if row.iter().any(|v| v.ran && v.hash != want) {
            return Err("entity layout: the workload's hash differs from the PC's (HASHES)");
        }
    }
    Ok(c)
}

/// `TRINO_STEP:entity layout …` and a `TRINO_ENTITY_COST:` line per cell.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn log(platform: &mut dyn Platform, c: &EntityCost) {
    let mut line: TextBuf<192> = TextBuf::new();
    let _ = core::fmt::Write::write_fmt(
        &mut line,
        format_args!(
            "TRINO_STEP:entity layout entity_bytes={} slot_bytes={} actor_bytes={} \
             motion_bytes={} work={WORK} evict_bytes={EVICT_BYTES}\n",
            size_of::<Entity>(),
            size_of::<Option<Entity>>(),
            size_of::<Actor>(),
            size_of::<Motion>(),
        ),
    );
    platform.log(line.as_str());
    for row in &c.cells {
        for (name, v) in LAYOUTS.iter().zip(row) {
            let mut line: TextBuf<320> = TextBuf::new();
            let _ = if v.ran {
                core::fmt::Write::write_fmt(
                    &mut line,
                    format_args!(
                        "TRINO_ENTITY_COST: layout={name} n={} frames={} update_us={} \
                         update_cold_us={} query_us={} query_cold_us={} snapshot_us={} \
                         hash_us={} evict_us={} bytes={} hash={:08x}\n",
                        v.n,
                        v.frames,
                        Hundredths(v.update_cus),
                        Hundredths(v.update_cold_cus),
                        Hundredths(v.query_cus),
                        Hundredths(v.query_cold_cus),
                        Hundredths(v.snapshot_cus),
                        Hundredths(v.hash_cus),
                        Hundredths(v.evict_cus),
                        v.bytes,
                        v.hash
                    ),
                )
            } else {
                core::fmt::Write::write_fmt(
                    &mut line,
                    format_args!(
                        "TRINO_ENTITY_COST: layout={name} n={} bytes={} skipped=heap\n",
                        v.n, v.bytes
                    ),
                )
            };
            platform.log(line.as_str());
        }
    }
}

/// µs ×100 written as `12.34`.
struct Hundredths(u32);

impl core::fmt::Display for Hundredths {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}.{:02}", self.0 / 100, self.0 % 100)
    }
}
