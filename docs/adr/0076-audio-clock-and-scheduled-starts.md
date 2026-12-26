# ADR 0076: The mixer's clock and starts scheduled on it

Status: accepted (2026-12-25). GitHub #269, item 2. Builds on ADR 0075.

## Context

A voice starts in whatever buffer the call lands in, so two sounds asked for in different frames, or
an effect meant for the beat, land up to a buffer apart. A game could not say *when*.

## Decision

- **`audio_clock() -> Option<f64>`**: seconds of sound made so far. The PC's counts the frames its
  mixer made (`Mixer::clock`); the Web's is the `AudioContext`'s `currentTime`. It isn't the frame's
  clock: it stands still while a lost device is replaced, and before a page's first click (at zero).
  What it says now is heard a device buffer later. `f64` holds a sample for longer than anyone plays.
  A PC with no output device at all has no clock: `None`, and `AudioFeatures::schedule` is false.
- **`schedule_voice(sound, params, looped, at)`** and **`schedule_music_layers(layers, looped, at)`**
  take a time on it. Equal times are equal samples, whatever frame each call was made in. On the PC
  the time is rounded to a sample and the voice joins its buffer there; on the Web it is the
  source's own `start(when)`.
- **A time that has passed, or NaN, is now.** A late call is heard late rather than lost. On the Web
  "now" is 30 ms ahead, as for any track there, so that a set's layers start together, and a time
  less than 30 ms ahead is that too. An **infinite**
  time is refused: no voice, and the music doesn't change.
- **A waiting voice** is playing (`voice_playing`), at position 0, counts against the voice limit and
  can be stopped, moved or repitched. It ducks nothing until it sounds. While a lost device is replaced
  a one-shot is kept only for a time still ahead; without a device at all, never (ADR 0075 §1). Held (`pause_bus`) past its
  time, it starts when it is let go, from the top.
- **Layers take over:** the set that plays goes on to the last sample before `at`, and the new one
  starts on it. The music's controls are the new set's from the call on (a layer faded in while it
  waits ramps from its start).
- **One change waits at a time.** Another one, scheduled or not (`crossfade_music`,
  `crossfade_music_layers`, `play_music`), takes the place of the one that waits, sooner or later
  than it: what waited never sounds, and what plays goes on until the new one's time. With B set for
  20 000 and then C for 5 000, A plays to 5 000 and C after it.
- **`cancel_music_change()`** calls off the change that waits: the music goes on, and its controls
  are its own again (silent layers too). It does nothing once the change's time came. `stop_music`
  stops both.
- **`schedule_music_crossfade(layers, looped, at, fade_ms, sync)`** is the same change with a fade
  that begins at `at` and, with `sync`, from where the old set's first layer will be then.
  `schedule_music_layers` is this with no fade, from the top.
- **Paused** (`pause_music`) while a change waits, the old music is kept: let go before the change's
  time it plays on to it; let go after, the new set starts. The clock doesn't stop for it, so `at` and
  a `sync` position are as the call took them: after a pause, schedule again. Music that was already
  paused at the call is kept the same way: the new set isn't paused and starts at `at`, but until then
  the old one can be let go, or the change called off, and it goes on from where it stood.
- **`AudioFeatures::schedule`**; the default (the consoles) plays at once and has no clock.
- **Captions** show at the call, not at the time.

## Beats

The engine has no tempo. The next beat of a track started at `t0` with beats of `b` seconds is
`t0 + ((clock - t0) / b).ceil() * b`: keep `t0`, the time given to `schedule_music_layers`. Ask at
least a frame and a buffer ahead (50 ms does).

**The formula loses the beat when the track stops and the clock doesn't:** after `pause_music` or
`pause_bus`, and on the Web when a hidden tab lets a streamed track run dry. Take `t0` again when the
music goes on: `t0 = clock - music_position()` (on the Web a track let go starts 30 ms later: read
both once it moves).

## Testing

`crates/platform-pc/tests/audio_clock.rs` counts samples through the offline mixer. In the browsers
the `audio control` step checks the clock, a waiting voice and which tracks a change replaced, paused
or called off leaves playing, and the `stereo music` step renders a level cut, faded and called off
in the middle of a ramp. That step also runs the backend itself over an `OfflineAudioContext` and
reads back the sample its starts, layer ramps, pauses and moved voices fall on. All its calls come at
the clock's zero: equal times asked for in different frames share a sample by Web Audio's own rule
for `start(when)`, not by a test.
