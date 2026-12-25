# ADR 0076: The mixer's clock and starts scheduled on it

Status: accepted (2026-12-25). GitHub #269, item 2. Builds on ADR 0075.

## Context

A voice starts in whatever buffer the call lands in, so two sounds asked for in different frames, or
an effect meant for the beat, land up to a buffer apart. A game could not say *when*.

## Decision

- **`audio_clock() -> Option<f64>`**: seconds of sound made so far. The PC's counts the frames its
  mixer made (`Mixer::clock`); the Web's is the `AudioContext`'s `currentTime`. It isn't the frame's
  clock: it stands still while a lost device is replaced, and before a page's first click. What it
  says now is heard a device buffer later. `f64` holds a sample for longer than anyone plays.
- **`schedule_voice(sound, params, looped, at)`** and **`schedule_music_layers(layers, looped, at)`**
  take a time on it. Equal times are equal samples, whatever frame each call was made in. On the PC
  the time is rounded to a sample and the voice joins its buffer there; on the Web it is the
  source's own `start(when)`.
- **A time that has passed, or NaN, is now.** A late call is heard late rather than lost.
- **A waiting voice** is playing (`voice_playing`), at position 0, counts against the voice limit and
  can be stopped, moved or repitched. It ducks nothing until it sounds. Held (`pause_bus`) past its
  time, it starts when it is let go, from the top.
- **Layers take over:** the set that plays goes on to the last sample before `at`, and the new one
  starts on it. The music's controls are the new set's from the call on. Schedule the change once:
  a second call replaces the first set while it still waits.
- **`AudioFeatures::schedule`**; the default (the consoles) plays at once and has no clock.
- **Captions** show at the call, not at the time.

## Beats

The engine has no tempo. The next beat of a track started at `t0` with beats of `b` seconds is
`t0 + ((clock - t0) / b).ceil() * b`: keep `t0`, the time given to `schedule_music_layers`. Ask at
least a frame and a buffer ahead (50 ms does).

## Testing

`crates/platform-pc/tests/audio_clock.rs` counts samples through the offline mixer. The browsers'
`audio control` step checks the clock and a waiting voice; that equal times share a sample there is
Web Audio's own rule for `start(when)`, not measured by a test.
