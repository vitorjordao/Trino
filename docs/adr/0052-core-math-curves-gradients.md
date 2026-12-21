# ADR 0052: Core math for ports: rotations, scalar helpers, curves and gradients

Status: accepted (December 2026). Implemented in `trino-core` (`math3d`, `scalar`, `curve`,
`gradient`, a private `trig`), `trino-scene` (`curve`), `xtask curve`, and checked by the
`math helpers` self-test step of castle64. GitHub #183.

## Context

The core had `Quat::nlerp`, an XYZ Euler matrix and the raster's coarse `sin`/`atan2`/`sqrt`.
A port needs the rest of the everyday math (rotations from and to Euler angles, `slerp`,
`look_rotation`, `smooth_damp`, `move_towards`, curves, gradients), and each game wrote its
own copy. The engine does not promise Unity's bits: a game held to recorded trajectories
keeps a layer of its own. What the engine does promise is the same bits on every target,
and a meaning that is written down. The functions are written from their published
definitions; no Unity source was consulted.

## Decisions

### 1. Angles are radians

Every function in the core takes and returns radians (`DEG_TO_RAD` and `RAD_TO_DEG` are in
`scalar`). Unity mixes degrees (`Quaternion.Euler`, `Mathf.DeltaAngle`) with radians
(`Mathf.Sin`); the engine already used radians (`Mat34::rotation`, `math3d::sin`). One unit
keeps a port's conversions at its edge, where `docs/unity/MIGRATING.md` step 4.2 lists them.

### 2. `EulerOrder` says what is applied about the fixed world axes

`EulerOrder::Zxy` means the rotation about Z first, then X, then Y, all about the fixed
world axes: `R = Ry Rx Rz`, which is Unity's `Quaternion.Euler`. `Xyz` is the order the
engine's matrix path already used (`R = Rz Ry Rx`). All six orders exist; `to_euler` is
derived from the rotation matrix with the permutation's parity as a sign, and is tested to
invert `from_euler` in every order. At gimbal lock (the middle angle within about `3e-4` rad
of a right angle) the first angle is 0 and the third takes the rest.

### 3. A private, accurate `trig`

`math3d::sin`, `atan2` and `sqrt` are for a raster: 1e-3, 5e-3 and 4e-6 of error. Composing
a rotation, converting it to Euler angles and back, or slerping for a second needs f32's
last bits, so the new helpers use `trig::{sin_cos, atan2, sqrt}`: Taylor series with a fixed
operation order and no libm, bit-identical on every target. They are not public and the old
functions and `Vec3::normalized` are **unchanged**: recordings and goldens depend on their
bits. Making the new ones public (or replacing the old) is a separate, breaking decision.

Accuracy is measured, not assumed: the unit tests compare against an **f64** reference (never
the host's f32 libm, which differs between machines) over exact grids and an integer
generator, and count the error in ulps of the f32 result. The worst cases are `atan2` 3 ulp,
`sqrt` 1 ulp, and `sin`/`cos` 3 ulp where the result is at least 0.5 in magnitude (2.03e-7
absolute everywhere, which near a zero is many ulp of a tiny result). The bounds are pinned
at those values.

### 4. `smooth_damp` is the exact spring

A critically damped spring has a closed form, so the step is that solution (with `e^-x` as
the reciprocal of a degree-6 polynomial: positive and falling, so any `dt` settles and none
blows up). One step of 0.1 s and ten of 0.01 s agree to the polynomial's error. The speed
cap limits how far the spring may see the target (`max_speed * smooth_time`), and a step
that would cross the target lands on it with zero velocity. Unity's `Mathf.SmoothDamp` is
the same spring with another approximation of the exponential: they agree to about three
digits, and the migration guide says so.

### 5. `Curve` and `Gradient` borrow their keys

`Curve<'a>` holds `&[CurveKey]` and `Gradient<'a>` two slices, so the data can be a `const`
(`no_std`, no allocation, no parser on a console) or an array the game builds. The key
type is `CurveKey` because `Key` is the keyboard's. Segments are cubic Hermite with the
tangents as slopes (value per unit time), scaled by the segment's length; an infinite tangent
makes a segment a step. `Wrap` (`Clamp`, `Loop`, `PingPong`) is set apart for before the
first key and after the last. Evaluation never panics: no keys, one key, a NaN time and keys
out of order all give a value, and `validate()` says what is wrong. Gradients keep colors
and alphas apart (an artist adds a fade without a new color key), `Blend` rounds half up per
channel and `Fixed` holds each key up to its own time. No weighted keys.

### 6. Curves are authored as text and delivered as `const` Rust

"Authorable in RON, usable from game data" has a cheaper answer than a new binary format:
`*.curve.ron` (`trino_scene::curve::CurveDef`, `deny_unknown_fields`, a `version`) is read at
build time and `cargo xtask curve export` writes the resolved keys as `const` Rust, as `scene
export` does for scenes. The tangent kinds (`Auto`, `Flat`, `Linear`, `Slope(s)`, `Step`) are
resolved there, so the engine's evaluator has one job and the file is the only place with an
opinion about "auto". No new `TREC`-like format means no new fuzz target; the guard is a
drift test (`curve_cli`), and the cookbook's RON block is compared with the file.

### 7. Particle effects read them through `ParticleLook`

`ParticleSystem::draw_with(renderer, &ParticleLook)` replaces the emitter's linear size and
tint with a `Curve` and a `Gradient` over the fraction of the life lived; `draw` calls it
with `ParticleLook::LINEAR`, so no existing effect changes by a bit. The baked `TPFX` format
is not extended: the look is code, which is where a port wants it.

## Consequences

- The `math helpers` step pins three hashes on the PC, the Web and the 3DS. `CURVE_HASH` and
  `GRADIENT_HASH` were derived by a separate f32 emulation of the definitions; `MATH_HASH`
  was **recorded on the PC** (the by-hand reference values are in the tests, the hash only
  keeps the targets together). The same function was also run once over wasm32 in Node and
  gave the same three. Azahar runs it with `cargo xtask test 3ds`.
- **ROM size.** The helpers are code the self-test calls, so they are linked into the self-test
  ROM, where the 4 MB console's heap has little to spare. So `sin_cos`, `sqrt`, `atan2` and the
  vector normalizers are `#[inline(never)]` (one copy each, not one per quaternion helper), the
  console build optimizes the helpers for size, `ParticleSystem::draw` and `draw_with` share
  one function on slices for every capacity (`draw` with no `Curve` or `Gradient` behind it, so
  a game that never calls `draw_with` does not link them), and the step's `Fold` outlines its
  per-float hashing. The baked curve is a Rust `const` (`curves_gen.rs`), not an asset loaded at
  start-up. These shrink the 3DS ROM too.
- **The N64 does not check these helpers on the console.** In the CI run of the N64 ROM job
  (the 4 MB pass; heap total in bytes, main 2,137,392) the fully linked step made it 2,118,096
  (-19,296) and the palette-meshes step ran out of memory; after the outlining and size
  optimization above it was 2,130,352 (-7,040), which got past the palette meshes and ran out
  after the micro scenes (a 45,296-byte allocation), where main ends with a top of 55,848
  bytes: the real headroom at that stage is under 7 KB. As with the physics casts (GitHub
  #110), the quaternion, vector, scalar, curve and gradient checks are compiled out with
  `#[cfg(target_os = "none")]`: the step logs `TRINO_STEP:math helpers: ... left out on the N64
  (trig kept)` and computes only `TRIG_HASH`: the core's `sin_cos`, `atan2` and `sqrt` folded
  over 64 angles and vector pairs (through `Quat::angle_axis` and `Vec3::signed_angle`) into an
  FNV-1a `u32`, **recorded on the PC**. Those are the primitives whose bits depend on the FPU;
  every other helper is built from them and from `+ - * /`. By a host proxy (castle64 with a
  stub platform, size-optimized, the console's cfg approximated; not the console build) the
  N64 step then adds about 1.7 KB to the ROM, against 19.9 KB for the full step in the same
  proxy. The N64 build was not run when this was written: there is **no N64 result for
  `TRIG_HASH` yet**.
- The VR4300 and the ARM11 pay for polynomials, not for libm: a few dozen multiplies a call.
- `to_euler` is less exact within about `3e-4` rad of gimbal lock (f32 conditioning, not a
  bug); the tests state the tolerance.
