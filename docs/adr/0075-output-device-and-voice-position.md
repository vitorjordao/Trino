# ADR 0075: The output device comes back, a voice's position, layers that fade

Status: accepted (2026-12-25). GitHub #269, items 1, 3 and 4. Builds on ADR 0021, 0044, 0061 and
0074.

## Context

Three things a shipped game needs from the audio and didn't have:

- the PC opened the default output once: unplug the headphones and the game was silent until it was
  started again;
- a voice's position could be neither read nor set;
- `play_music_layers` cut the set that was playing.

## 1. A lost device

- **A thread holds the device** (`platform-pc/src/audio/output.rs`). When the stream reports an
  error that ends it, the thread closes it and opens the *current* default device: at once, then
  every 250 ms, doubling to 2 s. A device that died within five seconds of opening waits before the
  next try, so one that fails as it opens doesn't spin. A glitch (`Xrun`), a refused priority and a
  reroute the system did by itself keep the stream.
- **Nothing advances while there is no device.** Only the device pulls the mixer, so every voice,
  loop, layer, fade and stream stands at the sample it had reached and goes on from there. At most
  the one buffer the old device had taken and not played is missing.
- **A one-shot asked for meanwhile is not born** (`play_sound`, `play_sound_with`, `play_voice`
  without a loop): it belongs to its moment, and 200 of them kept for the device's return came out as
  one full-scale burst. `play_voice` answers a voice that is already over; `None` would tell a
  `VoicePool` to stop a loop and make room. A loop and the music start and wait, as above.
- **The mixer keeps its rate.** Clips are resampled to it at load; a new device at another rate
  gets the *mix* resampled (`Feed`, linear), instead of every clip again. At the same rate nothing
  is resampled: the same bytes as before.
- **No device at the start** is as before: silent, and nobody retries (a CI runner).
- `PcAudio::{device_playing, device_reopened}` say so. `OutputDevice` is the seam: the tests hold a
  device of their own, pull it, take it away and give it back.
- **A default that changes** is followed. What each system does was read in cpal 0.18.2's source,
  the oldest version allowed: 0.18.1 said `DeviceChanged` on Windows without moving the stream.

  | | the default changes | it goes away, with no other |
  |---|---|---|
  | Windows (WASAPI) | `StreamInvalidated`: the thread opens the new default | `DeviceNotAvailable`: tried until one opens |
  | macOS (CoreAudio) | the system moves the stream, `DeviceChanged`: it is kept | paused, `DeviceNotAvailable`: tried until one opens |
  | Linux (ALSA) | nothing is said: the sound server behind ALSA's `default` moves the stream, or it stays | `DeviceNotAvailable`: tried until one opens |

  No physical device was pulled on any of them: the tests hold a stand-in.
- The browsers move an `AudioContext` between devices by themselves; the consoles have one.

## 2. A voice's position

`voice_position(voice) -> Option<f64>` and `set_voice_position(voice, seconds) -> bool`, on the PC
and the Web (`AudioFeatures::voice_position`).

- **Seconds of the sound**, not of the clock: at pitch 2 two of them pass a second. `f64`, because
  an `f32` loses the sample after about three minutes at 48 kHz.
- A loop wraps, a one-shot past its end is over, NaN or a negative number is the start, and an
  infinite one is refused (`false`, and the voice plays on).
- It jumps: the caller fades first where that would click.
- A streamed voice opens a decoder at the new place (ADR 0044 §3) outside the mixer's lock. On the
  PC's device its first samples come when the stream worker has decoded them.
- On the Web a voice whose pitch changed counted all its past at the new pitch; its position is now
  carried over at the change.
- The consoles keep the default (`None`, `false`): their code and bakes don't change.

## 3. Layers replaced with a fade

`crossfade_music_layers(layers, looped, fade_ms)`. The set that plays goes from each layer's own
gain to silence while the new layer 0 comes in, both on linear ramps, so no gain moves more than
`1 / fade frames` a frame. The new layers start together, on the same sample. With nothing playing,
or the music paused, there is nothing to fade from and layer 0 starts at full. The default (the
consoles) is `play_music_layers`, which still cuts, sample for sample as before.

## 4. Captions and the controls

`Captions::wrap` forwarded the calls of ADR 0021 and none of the later ones, so a game with captions
on got the trait's defaults: a crossfade cut, `pause_music` did nothing. It forwards all of them now,
except on the N64, which does few of them and pays for code in RAM.

## 5. Testing

`crates/platform-pc/tests/audio_device.rs` compares a game whose device was lost with one whose
device stayed, sample by sample, and does the same with a device at another rate; positions, loaded
and streamed; the biggest step of a fade. `crates/core/tests/access.rs` holds the captions' wrapper
to every control. The browsers read a position back in the `audio control` step.
