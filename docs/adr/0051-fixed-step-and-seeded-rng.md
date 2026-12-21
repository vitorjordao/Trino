# ADR 0051: A fixed-step accumulator and a seeded generator for ported simulations

Status: accepted (December 2026). Implemented in `trino-core` (`fixed_step`, `rng`), checked
by the `sim helpers` self-test step of castle64 and by `crates/core/tests/sim_helpers.rs`.
GitHub #182.

## Context

`Game::update` runs once a frame with the measured `dt`. A game whose numbers were tuned
at a fixed step (Unity's `FixedUpdate` at 0.02 s: jump distances, a boss's timings) has to
keep that step at any frame rate, and each game so far wrote its own accumulator and its
own random generator. A second need rides along: the state a replay, a rollback or a
checkpoint restores must include the generator that decides what the game does, and must
not include the one that only decorates.

## Decisions

### 1. `FixedStep` counts integer microseconds

`FixedStep::advance(dt)` rounds `dt` to whole microseconds (`math3d::to_i32`, whose
saturation and NaN rule are defined on the float's bits) and adds `microseconds * hz` to a
`u64`; one step is `1_000_000` units. There is no float drift and no `acc -= step`
rounding, the leftover fraction is exact, and the same `dt` series gives the same counts
on every target and in a `TREC` recording (which stores `dt`'s bits). A float accumulator
would also be deterministic, but its counts depend on how an `acc >= step` comparison
rounds at the boundary; the integer one has none.

### 2. The catch-up is capped, and the fraction survives the cap

At most `max_steps` (default 5) run in a frame; the whole steps owed beyond that are
discarded (`Steps::dropped`) and the sub-step fraction stays, so `alpha` is continuous.
A stalled frame slows the simulation's clock for one frame; it does not start a spiral.

### 3. `hz` is `1..=1000`, `dt <= 0` or NaN adds nothing

No panics in the core: out-of-range values are clamped. A pause is a `dt` of 0.

### 4. `Rng` is SplitMix64

One `u64` of state, `Copy`, all integer arithmetic, every seed valid, published reference
outputs to pin it (`the_sequence_is_splitmix64`). `below(n)` is Lemire's multiply-shift
with rejection (no modulo bias); `next_f32` takes 24 bits, so every value is exact and 1.0
never comes out. The algorithm is part of the engine's contract: changing it changes every
recording.

### 5. The rule for generators

The simulation's `Rng` is a field of the state, advances only inside the fixed step and is
hashed with `Rng::hash_into`. Cosmetic randomness uses another `Rng`, outside the state and
the hash. The module documentation and the cookbook say so, and the cookbook's checkpoint
recipe tests both halves.

### 6. What is not here

No `Game::fixed_update` hook and no `Time.timeScale`: the loop stays the game's (the recipe
is ten lines), and `FixedStep` is not hashed or saved by itself because a checkpoint calls
`reset`. The generator is not .NET's `System.Random`: a port that must regenerate a level
from a .NET seed keeps its own.

## Consequences

- The consoles pay a 64-bit multiply per `Rng` draw and a 64-bit divide per frame in
  `advance`; both are native on the VR4300. On the ARM11 the multiply is a few instructions and the divide a
  compiler-builtins call (`__aeabi_uldivmod`), once per frame.
- A pinned hash of a long `Rng` run and of a long `dt` series (`RNG_HASH`,
  `FIXED_STEP_HASH`, computed by an independent implementation) is checked on the PC, in
  the browsers, in ares and in Azahar by the `sim helpers` step.
