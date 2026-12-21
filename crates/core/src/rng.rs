//! A small seeded random generator that is the same on every target (issue #182).
//!
//! [`Rng`] is SplitMix64, as published by Sebastiano Vigna: a 64-bit counter
//! that moves by a fixed odd increment and is scrambled by two xor-shifts and
//! two multiplications. It is `Copy`, needs no allocation, has no seed to
//! avoid (zero works), visits all `2^64` states, and is only integer
//! arithmetic, so the PC, the Web, the N64 (VR4300, 64-bit) and the 3DS
//! (ARM11, which runs the 64-bit multiply as a few 32-bit ones) give the
//! same sequence bit for bit. The state is one `u64`, so a checkpoint saves
//! it by copying the struct and a state hash takes it with
//! [`Rng::hash_into`].
//!
//! # The rule: the simulation's generator lives in the state
//!
//! A generator that decides what the *game* does (a loot roll, an enemy's
//! pick, a spawn point, a level built from a seed) is part of the state:
//!
//! - it is a field of the game struct, next to the things it changes;
//! - it is hashed in [`Game::state_hash`](crate::Game::state_hash) and saved
//!   with the rest, so a replay, a rollback and a checkpoint restore it;
//! - it advances only inside the fixed step, never in `render` and never per
//!   frame, or the sequence would depend on the frame rate.
//!
//! Randomness that only *shows* (the jitter of a spark, a screen shake, which
//! idle animation plays) uses **another** `Rng`, owned by the code that draws
//! it and left out of the hash. Then drawing one more spark cannot change the
//! next roll of the simulation, and a replay played with the effects off is
//! the same replay. Two generators with different seeds are two independent
//! streams; do not derive one from the other's output.
//!
//! The sequence is part of the engine's contract and is pinned: the first
//! outputs of seeds `0` and `1234567` are the published reference values
//! (`the_sequence_is_splitmix64`), and the `sim helpers` self-test step checks
//! a hash of a longer run in the PC's tests, in the browsers, in ares and in
//! Azahar. Changing the algorithm changes every recorded run, so it does not
//! change.

use crate::replay::StateHasher;

/// SplitMix64's increment (the 64-bit golden ratio).
const GAMMA: u64 = 0x9e37_79b9_7f4a_7c15;

/// A seeded, `Copy` pseudo-random generator (SplitMix64). See the
/// [module](self) for the rule on which generator the simulation uses.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rng {
    state: u64,
}

impl Rng {
    /// A generator that starts at `seed`. Every seed is valid; equal seeds give
    /// equal sequences on every target.
    pub const fn new(seed: u64) -> Rng {
        Rng { state: seed }
    }

    /// The whole generator, for a save file or a snapshot. [`from_state`]
    /// resumes exactly where it was.
    ///
    /// [`from_state`]: Rng::from_state
    pub const fn state(&self) -> u64 {
        self.state
    }

    /// A generator resumed from [`state`](Rng::state).
    pub const fn from_state(state: u64) -> Rng {
        Rng { state }
    }

    /// The next 64 random bits.
    pub fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(GAMMA);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// The next 32 random bits (the high half of [`next_u64`](Rng::next_u64),
    /// the better mixed one).
    pub fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }

    /// A float in `[0, 1)`: 24 random bits (an `f32`'s whole mantissa) times
    /// `2^-24`, so every value is exact and `1.0` never comes out.
    pub fn next_f32(&mut self) -> f32 {
        // i32 -> f32 is one instruction on every target (u32 -> f32 is not).
        let bits = (self.next_u64() >> 40) as i32;
        bits as f32 * (1.0 / 16_777_216.0)
    }

    /// A float in `[lo, hi)`: `lo + (hi - lo) * next_f32()`.
    pub fn range_f32(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.next_f32()
    }

    /// An integer in `[0, n)` with no modulo bias (Lemire's multiply-shift
    /// with rejection; a retry is rarer than one in `n / 2^32`). `below(0)`
    /// is 0.
    pub fn below(&mut self, n: u32) -> u32 {
        if n == 0 {
            return 0;
        }
        let mut m = self.next_u32() as u64 * n as u64;
        if (m as u32) < n {
            let threshold = n.wrapping_neg() % n;
            while (m as u32) < threshold {
                m = self.next_u32() as u64 * n as u64;
            }
        }
        (m >> 32) as u32
    }

    /// `true` with probability `p` (`p <= 0` never, `p >= 1` always).
    pub fn chance(&mut self, p: f32) -> bool {
        self.next_f32() < p
    }

    /// Feed the generator's state to a [`StateHasher`], so a game's
    /// [`state_hash`](crate::Game::state_hash) covers it:
    /// `self.rng.hash_into(&mut h)`.
    pub fn hash_into<'a>(&self, h: &'a mut StateHasher) -> &'a mut StateHasher {
        h.u64(self.state)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The reference values below come from the published definition
    // (Vigna's `splitmix64.c`: state += 0x9e3779b97f4a7c15, then the two
    // xor-shift-multiply rounds and a final xor-shift), computed independently
    // of this file, not recorded from it.

    #[test]
    fn the_sequence_is_splitmix64() {
        let mut r = Rng::new(0);
        let got: [u64; 5] = core::array::from_fn(|_| r.next_u64());
        assert_eq!(
            got,
            [
                0xe220_a839_7b1d_cdaf,
                0x6e78_9e6a_a1b9_65f4,
                0x06c4_5d18_8009_454f,
                0xf88b_b8a8_724c_81ec,
                0x1b39_896a_51a8_749b,
            ]
        );
        let mut r = Rng::new(1_234_567);
        let got: [u64; 5] = core::array::from_fn(|_| r.next_u64());
        assert_eq!(
            got,
            [
                0x599e_d017_fb08_fc85,
                0x2c73_f084_5854_0fa5,
                0x883e_bce5_a3f2_7c77,
                0x3fbe_f740_e917_7b3f,
                0xe3b8_3467_08cb_5ecd,
            ]
        );
    }

    #[test]
    fn narrower_draws_are_slices_of_the_same_stream() {
        // next_u32 is the high half of the next u64; next_f32 the top 24 bits.
        let mut a = Rng::new(0);
        assert_eq!(a.next_u32(), 0xe220_a839);
        assert_eq!(a.next_u32(), 0x6e78_9e6a);
        let mut b = Rng::new(0);
        // 0xe220a8 / 2^24 (the first output's top 24 bits).
        assert_eq!(b.next_f32(), 0xe2_20a8u32 as f32 / 16_777_216.0);
    }

    #[test]
    fn floats_stay_in_their_range() {
        let mut r = Rng::new(99);
        for _ in 0..10_000 {
            let f = r.next_f32();
            assert!((0.0..1.0).contains(&f), "{f}");
            let g = r.range_f32(-3.0, 5.0);
            assert!((-3.0..5.0).contains(&g), "{g}");
        }
        // The largest 24-bit draw is 1 - 2^-24: still below 1.
        assert_eq!(
            16_777_215.0f32 * (1.0 / 16_777_216.0),
            1.0 - 1.0 / 16_777_216.0
        );
    }

    #[test]
    fn below_covers_its_range_without_leaving_it() {
        let mut r = Rng::new(7);
        let mut seen = [0u32; 6];
        for _ in 0..6_000 {
            let v = r.below(6);
            seen[v as usize] += 1;
        }
        // A fair die over 6000 rolls: every face near 1000.
        for (face, n) in seen.iter().enumerate() {
            assert!((850..1150).contains(n), "face {face} came up {n} times");
        }
        assert_eq!(r.below(0), 0);
        assert_eq!(r.below(1), 0);
        // A bound that is not a power of two exercises the rejection branch's
        // threshold: still in range.
        for _ in 0..1_000 {
            assert!(r.below(0x8000_0001) < 0x8000_0001);
        }
    }

    #[test]
    fn chance_is_never_and_always_at_its_ends() {
        let mut r = Rng::new(3);
        for _ in 0..1_000 {
            assert!(!r.chance(0.0));
            assert!(r.chance(1.0));
        }
        let hits = (0..10_000).filter(|_| r.chance(0.25)).count();
        assert!((2_300..2_700).contains(&hits), "{hits}");
    }

    #[test]
    fn a_copy_is_a_checkpoint() {
        let mut r = Rng::new(42);
        r.next_u64();
        let saved = r;
        let a: [u32; 4] = core::array::from_fn(|_| r.next_u32());
        let mut again = Rng::from_state(saved.state());
        let b: [u32; 4] = core::array::from_fn(|_| again.next_u32());
        assert_eq!(a, b);
        assert_eq!(saved.state(), Rng::new(42).state().wrapping_add(GAMMA));
    }

    #[test]
    fn hashing_the_state_is_hashing_its_u64() {
        let r = Rng::new(0x0102_0304_0506_0708);
        let mut h = StateHasher::new();
        r.hash_into(&mut h);
        let mut want = StateHasher::new();
        want.u64(0x0102_0304_0506_0708);
        assert_eq!(h.value(), want.value());
        // It moves with the generator.
        let mut r2 = r;
        r2.next_u32();
        let mut h2 = StateHasher::new();
        r2.hash_into(&mut h2);
        assert_ne!(h.value(), h2.value());
    }
}
