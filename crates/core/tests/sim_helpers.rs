//! The helpers a ported simulation leans on (issue #182): `FixedStep` and
//! `Rng` through the public API, a recording of a game that uses both
//! replaying hash for hash, and the three cookbook recipes. The code between
//! `// snippet:` markers is shown by `docs/COOKBOOK.md` (guarded by
//! `xtask/tests/doc_snippets.rs`), so what the recipes say is what runs here.

use trino_core::replay::{HEADER_LEN, Header, Session};
use trino_core::{
    Audio, FixedStep, Game, InputState, MusicId, PlayersInput, Renderer, Rng, SoundId, StateHasher,
    Vec2,
};

struct Mute;
impl Audio for Mute {
    fn play_sound(&mut self, _: SoundId) {}
    fn play_music(&mut self, _: MusicId, _: bool) {}
    fn stop_music(&mut self) {}
    fn set_master_volume(&mut self, _: f32) {}
}

// ------------------------------------------------------- recipe 1: steps ----

// snippet: cookbook-fixed-step
/// The body the simulation moves. It keeps where it was a step ago, so the
/// renderer can draw it between the two.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Ball {
    prev_y: f32,
    y: f32,
    vy: f32,
}

struct Sim {
    ball: Ball,
    clock: FixedStep,
    alpha: f32,
}

impl Sim {
    fn new() -> Sim {
        let ball = Ball {
            prev_y: 0.0,
            y: 0.0,
            vy: 6.0,
        };
        // Unity's default FixedUpdate: 50 steps a second, at most 5 a frame.
        Sim {
            ball,
            clock: FixedStep::new(50),
            alpha: 0.0,
        }
    }

    /// `Game::update`: once a frame, with the measured `dt`.
    fn update(&mut self, dt: f32) {
        let steps = self.clock.advance(dt);
        for _ in 0..steps.count {
            self.step(self.clock.step_dt());
        }
        self.alpha = steps.alpha;
    }

    /// The simulation: runs at the fixed step only, never per frame.
    fn step(&mut self, dt: f32) {
        let b = &mut self.ball;
        b.prev_y = b.y;
        b.vy -= 9.81 * dt;
        b.y += b.vy * dt;
        if b.y < 0.0 {
            b.y = 0.0;
            b.vy = 6.0;
        }
    }

    /// `Game::render`: read the state, change nothing. Between the step
    /// before the last and the last one, by the leftover fraction.
    fn draw_y(&self) -> f32 {
        self.ball.prev_y + (self.ball.y - self.ball.prev_y) * self.alpha
    }
}
// snippet: end

/// Frames of `dt` until `secs` of wall time have passed; how many steps ran.
fn play(sim: &mut Sim, dt: f32, secs: f32) -> u32 {
    // A copy of the clock sees what `update` consumed.
    let mut probe = sim.clock;
    let (mut steps, mut t) = (0, 0.0);
    while t < secs {
        sim.update(dt);
        steps += probe.advance(dt).count;
        t += dt;
    }
    steps
}

#[test]
fn the_simulation_is_the_same_at_any_frame_rate() {
    // Whatever the frame rate, the ball ends where `n` fixed steps put it,
    // for the n that frame rate got to (the last step or two may still be
    // owed when the time runs out).
    for dt in [1.0 / 30.0, 1.0 / 60.0, 1.0 / 144.0, 0.013] {
        let mut sim = Sim::new();
        let n = play(&mut sim, dt, 2.0);
        assert!((97..=101).contains(&n), "{n} steps at dt {dt}");
        let mut by_hand = Sim::new();
        for _ in 0..n {
            by_hand.step(0.02);
        }
        assert_eq!(sim.ball, by_hand.ball, "dt {dt}");
    }
}

#[test]
fn the_picture_blends_the_last_two_steps() {
    let mut sim = Sim::new();
    sim.update(0.02);
    sim.update(0.02);
    // Two exact steps, nothing owed: drawn at the latest one.
    let b = sim.ball;
    assert!(b.y > b.prev_y);
    assert_eq!(sim.alpha, 0.0);
    assert_eq!(sim.draw_y(), b.prev_y);
    // Half a step later: half way between the last two.
    sim.update(0.01);
    assert_eq!(sim.ball, b);
    assert_eq!(sim.alpha, 0.5);
    assert_eq!(sim.draw_y(), b.prev_y + (b.y - b.prev_y) * 0.5);
}

#[test]
fn a_stall_runs_the_cap_and_no_more() {
    let mut sim = Sim::new();
    sim.update(10.0);
    let mut five = Sim::new();
    for _ in 0..5 {
        five.step(0.02);
    }
    assert_eq!(sim.ball, five.ball);
}

// ----------------------------------------------------- recipe 2: sequences ----

// snippet: cookbook-timer
/// A one-shot timer: what `Invoke("Reload", 2f)` or a `WaitForSeconds` is.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Timer {
    left: f32,
}

impl Timer {
    /// `true` on the one tick that crosses zero, `false` before and after.
    fn tick(&mut self, dt: f32) -> bool {
        if self.left <= 0.0 {
            return false;
        }
        self.left -= dt;
        self.left <= 0.0
    }
}
// snippet: end

// snippet: cookbook-sequence
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Beat {
    Warn,
    Strike,
    Rest,
}

/// What a coroutine's `yield return new WaitForSeconds(..)` lines become: a
/// table of how long each beat lasts. It is data, so it can sit in a RON file.
const ATTACK: [(f32, Beat); 3] = [(0.5, Beat::Warn), (0.25, Beat::Strike), (1.0, Beat::Rest)];

/// Where the coroutine is: plain numbers, so a snapshot, a state hash and a
/// replay take it like any other field.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Sequence {
    index: usize,
    elapsed: f32,
    entered: bool,
}

impl Sequence {
    const START: Sequence = Sequence {
        index: 0,
        elapsed: 0.0,
        entered: false,
    };

    /// Advance by `dt`; `on_start` gets each beat as it begins, in order, even
    /// when one tick spans several. `true` once the table is done.
    fn tick(&mut self, rows: &[(f32, Beat)], dt: f32, mut on_start: impl FnMut(Beat)) -> bool {
        self.elapsed += dt;
        while let Some(&(secs, beat)) = rows.get(self.index) {
            if !self.entered {
                self.entered = true;
                on_start(beat);
            }
            if self.elapsed < secs {
                return false;
            }
            // Keep the overshoot: a long tick does not stretch the next beat.
            self.elapsed -= secs;
            self.index += 1;
            self.entered = false;
        }
        true
    }
}
// snippet: end

#[test]
fn a_timer_fires_once_when_it_runs_out() {
    let mut t = Timer { left: 0.1 };
    let fired: Vec<bool> = (0..5).map(|_| t.tick(0.03)).collect();
    // 0.1 - 0.03 * 4 crosses zero on the fourth tick, and only then.
    assert_eq!(fired, [false, false, false, true, false]);
    assert!(!Timer { left: 0.0 }.tick(1.0));
}

/// The beats a table plays, with the tick each began on, for a `dt` series.
fn beats(dts: &[f32]) -> (Vec<(usize, Beat)>, Option<usize>) {
    let mut seq = Sequence::START;
    let mut log = Vec::new();
    let mut done = None;
    for (i, &dt) in dts.iter().enumerate() {
        if seq.tick(&ATTACK, dt, |b| log.push((i, b))) && done.is_none() {
            done = Some(i);
        }
    }
    (log, done)
}

#[test]
fn a_sequence_plays_its_beats_in_order_at_the_right_times() {
    // Ticks of 0.125 s (exact in binary, so the sums are exact): tick i ends
    // at 0.125 * (i + 1) s. Warn begins at once (tick 0) and lasts 0.5 s, so
    // Strike begins on tick 3, which ends at 0.5 s. Strike lasts 0.25 s: Rest
    // begins on tick 5 (0.75 s). Rest lasts 1.0 s, so the table is over on
    // tick 13 (1.75 s).
    let (log, done) = beats(&[0.125; 20]);
    assert_eq!(log, [(0, Beat::Warn), (3, Beat::Strike), (5, Beat::Rest)]);
    assert_eq!(done, Some(13));
}

#[test]
fn a_long_tick_still_starts_every_beat_once_in_order() {
    // 0.75 s in one tick spans Warn (0.5 s) and Strike (0.25 s) exactly and
    // starts Rest: three starts, in order, and the table is not over.
    let (log, done) = beats(&[0.75]);
    assert_eq!(log, [(0, Beat::Warn), (0, Beat::Strike), (0, Beat::Rest)]);
    assert_eq!(done, None);
    // One tick of 5 s runs the whole table, each beat exactly once.
    let (log, done) = beats(&[5.0]);
    assert_eq!(log.len(), 3);
    assert_eq!(done, Some(0));
}

#[test]
fn the_cursor_is_plain_data() {
    // Snapshot half way, play on, restore, play on again: the same beats.
    let mut seq = Sequence::START;
    seq.tick(&ATTACK, 0.6, |_| {});
    let saved = seq;
    let mut first = Vec::new();
    seq.tick(&ATTACK, 0.4, |b| first.push(b));
    let mut again = saved;
    let mut second = Vec::new();
    again.tick(&ATTACK, 0.4, |b| second.push(b));
    assert_eq!((first, seq), (second, again));
}

// -------------------------------------------------- recipe 3: checkpoints ----

// snippet: cookbook-checkpoint
/// Everything the next step depends on, and nothing else: plain `Copy`
/// data, the simulation's `Rng` and the sequence's cursor included.
#[derive(Clone, Copy, PartialEq, Debug)]
struct World {
    pos: Vec2,
    coins: u32,
    rng: Rng,
    attack: Sequence,
}

struct Run {
    world: World,
    checkpoint: World,
    /// Cosmetic randomness: its own generator, outside the world, so
    /// restoring a checkpoint does not rewind it and drawing more sparks
    /// never changes what the simulation rolls.
    sparks: Rng,
}

impl Run {
    fn new(seed: u64) -> Run {
        let world = World {
            pos: Vec2::ZERO,
            coins: 0,
            rng: Rng::new(seed),
            attack: Sequence::START,
        };
        Run {
            world,
            checkpoint: world,
            sparks: Rng::new(0xc0ffee),
        }
    }

    /// One fixed step: the only place the world's generator is used.
    fn step(&mut self, dt: f32) {
        let w = &mut self.world;
        w.pos.x += 2.0 * dt;
        if w.rng.chance(0.1) {
            w.coins += 1 + w.rng.below(3);
        }
        w.attack.tick(&ATTACK, dt, |_| {});
    }

    /// Touching a checkpoint is a copy.
    fn reach_checkpoint(&mut self) {
        self.checkpoint = self.world;
    }

    /// Dying is a copy back. What is not in `World` (the sparks) keeps going.
    fn respawn(&mut self) {
        self.world = self.checkpoint;
    }

    /// What `Game::state_hash` adds for this run: the world's fields by hand
    /// (floats by their bits), the generator through `hash_into`.
    fn hash(&self) -> u64 {
        let w = &self.world;
        let mut h = StateHasher::new();
        h.vec2(w.pos).u32(w.coins);
        w.rng.hash_into(&mut h);
        h.usize(w.attack.index).f32(w.attack.elapsed);
        h.bool(w.attack.entered);
        h.value()
    }
}
// snippet: end

#[test]
fn a_checkpoint_restores_the_world_and_replays_the_same_future() {
    let mut run = Run::new(2026);
    for _ in 0..40 {
        run.step(0.02);
    }
    run.reach_checkpoint();
    let at_checkpoint = run.hash();
    // The first time through the next 100 steps...
    for _ in 0..100 {
        run.step(0.02);
        // ...the renderer draws sparks all the while.
        run.sparks.next_u32();
    }
    let first_future = (run.world, run.hash());
    assert_ne!(first_future.1, at_checkpoint);
    // Die, and the world is what it was: same hash, and the same 100 steps
    // roll the same coins even though the sparks drew different numbers.
    run.respawn();
    assert_eq!(run.hash(), at_checkpoint);
    for _ in 0..7 {
        run.sparks.next_u32();
    }
    for _ in 0..100 {
        run.step(0.02);
        run.sparks.next_f32();
    }
    assert_eq!((run.world, run.hash()), first_future);
    assert!(run.world.coins > 0, "the run never rolled a coin");
}

#[test]
fn the_simulations_rng_is_in_the_hash_and_the_cosmetic_one_is_not() {
    let a = Run::new(1);
    let mut b = Run::new(1);
    assert_eq!(a.hash(), b.hash());
    b.sparks.next_u64();
    assert_eq!(a.hash(), b.hash(), "a spark moved the state hash");
    b.world.rng.next_u64();
    assert_ne!(a.hash(), b.hash(), "the world's generator is not hashed");
}

// ------------------------------------------------- recording and replaying ----

/// A game that steps a `FixedStep` and rolls an `Rng` in it.
struct Roller {
    clock: FixedStep,
    rng: Rng,
    steps: u32,
    dropped: u32,
    sum: u64,
}

impl Roller {
    fn new() -> Roller {
        Roller {
            clock: FixedStep::new(60).with_max_steps(4),
            rng: Rng::new(7),
            steps: 0,
            dropped: 0,
            sum: 0,
        }
    }
}

impl Game for Roller {
    fn update(&mut self, _: &InputState, _: &mut dyn Audio, dt: f32) {
        let s = self.clock.advance(dt);
        self.dropped += s.dropped;
        for _ in 0..s.count {
            self.steps += 1;
            self.sum = self.sum.wrapping_add(self.rng.below(1000) as u64);
        }
    }
    fn render(&mut self, _: &mut dyn Renderer) {}
    fn state_hash(&self) -> Option<u64> {
        let mut h = StateHasher::new();
        h.u32(self.steps).u32(self.dropped).u64(self.sum);
        h.f32(self.clock.alpha());
        self.rng.hash_into(&mut h);
        Some(h.value())
    }
}

/// The frame times of the recorded session: irregular, with a stall.
fn frame_dt(f: u32) -> f32 {
    match f {
        150 => 0.4,
        151 => 0.0,
        _ => (8_000 + (f * 7_919) % 17_000) as i32 as f32 * 1e-6,
    }
}

#[test]
fn a_recording_replays_with_the_same_steps_and_rolls() {
    const FRAMES: u32 = 400;
    let mut g = Roller::new();
    let mut out = Vec::new();
    let mut s = Session::record(
        Header::new("roller", (320, 240), 1, 2),
        &mut |b: &[u8]| out.extend_from_slice(b),
    );
    if let Some(h) = s.start(&g) {
        out[..HEADER_LEN].copy_from_slice(&h);
    }
    let idle = PlayersInput::single(InputState::IDLE);
    for f in 0..FRAMES {
        let (p, dt) = s.input(&idle, frame_dt(f)).unwrap();
        g.update(&p.players[0], &mut Mute, dt);
        s.after(&g, &p, dt, &mut |b: &[u8]| out.extend_from_slice(b));
    }
    let h = s.finish_header().unwrap();
    out[..HEADER_LEN].copy_from_slice(&h);
    let recorded = (g.steps, g.dropped, g.sum, g.state_hash());
    assert!(recorded.1 > 0, "the stall never hit the cap");

    let mut again = Roller::new();
    let mut s = Session::replay(&out, "roller", None).unwrap();
    s.start(&again);
    while let Some((p, dt)) = s.input(&PlayersInput::NONE, 0.0) {
        again.update(&p.players[0], &mut Mute, dt);
        assert!(s.after(&again, &p, dt, &mut |_: &[u8]| {}).is_none());
    }
    assert_eq!(s.frames(), FRAMES);
    assert_eq!(
        (again.steps, again.dropped, again.sum, again.state_hash()),
        recorded
    );
}

#[test]
fn equal_dt_series_give_equal_counts_and_a_perturbed_one_does_not() {
    let run = |bump: bool| {
        let mut f = FixedStep::new(60).with_max_steps(4);
        (0..400)
            .map(|i| {
                let dt = frame_dt(i) + if bump && i == 200 { 0.004 } else { 0.0 };
                let s = f.advance(dt);
                (s.count, s.dropped, s.alpha.to_bits())
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(run(false), run(false));
    assert_ne!(run(false), run(true));
    // The stall frame is the capped one.
    assert_eq!(run(false)[150].0, 4);
    assert!(run(false)[150].1 > 0);
}
