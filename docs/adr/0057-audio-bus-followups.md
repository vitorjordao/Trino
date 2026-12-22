# ADR 0057: Audio follow-ups — high-pass and band-pass bus filters, pausing a bus, the music's pan, a wider pitch range, Ogg masters shipped as they are

Status: accepted (December 2026). GitHub #198, the follow-up of ADR 0044 §4 (bus filters),
which named the missing pieces. The number was the next free one when this was written; other
open PRs also took numbers, so it may change.

Like ADR 0044 it is new methods with defaults on `Audio` and new fields on `AudioFeatures`: no
`GAME_API_VERSION` bump, and a backend that implements none of it behaves as before.
`Audio::audio_features` says which ones a backend does.

| | PC | Web | N64 | 3DS |
|---|---|---|---|---|
| low-pass bus filter | yes | yes | no | no |
| high-pass, band-pass bus filter | yes | yes | no | no |
| `pause_bus` | yes | yes | no | yes (`ndspChnSetPaused`) |
| `set_music_pan` | yes | yes | yes (channel gains) | yes (channel gains) |
| pitch range | 0.25..=4 | 0.25..=4 | 0.5..=2 | 0.5..=2 |
| Ogg master shipped as it is | yes | yes | decoded, VADPCM | decoded, DSP-ADPCM |

## 1. High-pass and band-pass filters

### Decisions

- **`BusFilter` grows two variants:** `HighPass { cutoff_hz }` and `BandPass { low_hz, high_hz }`
  (the edges may come in either order). One filter per bus, as before: a "small radio" is one
  band-pass, both ends cut.
- **Every edge is a 12 dB/octave Butterworth section** (Q = 1/√2). A band-pass is a high-pass at
  the lower edge followed by a low-pass at the upper one, on both backends, so they agree: the
  corner is -3 dB, a decade away is -40 dB. `BusFilter::high_pass_hz` and `low_pass_hz` name what
  each stage does, with every edge clamped to 20..=20 000 Hz and NaN reading the end where the
  stage does nothing you'd hear.
- **`AudioFeatures::bus_filter_high_pass`** (besides `bus_filter`, the low-pass) and
  `AudioFeatures::filters(&BusFilter)`. A backend that can't run a kind ignores the call and
  reads back `None`.
- **Retuning doesn't click.**
  - *PC:* a filter is two stages, a high-pass and a low-pass; an unused stage passes the signal
    and keeps its history as that signal. A cutoff that only moves keeps the stages' state and
    glides (direct form I continues from the outputs it produced, so a jump from 20 kHz to
    300 Hz continues the waveform instead of stepping). A change of shape (a low-pass becomes a
    high-pass or a band-pass) and a filter going on or off run the old chain beside the new one
    and cross-fade the two over 5 ms. A filter taken off before any audio went through it is
    gone at once, as before; one that played is gone after the fade, and then the bus mixes
    sample for sample as before.
  - *Web:* a bus gets a high-pass node then a low-pass node. A stage the filter doesn't use
    glides open (a high-pass at 0 Hz and a low-pass at Nyquist are pass-throughs in the spec)
    and the nodes leave the graph after 15 time constants; every frequency moves with
    `setTargetAtTime`.
  - The acceptance test (`retuning_a_filter_never_clicks`) runs a chord through thirteen changes
    and holds the largest step between two samples to 1.2× the chord's own. Without the
    cross-fade the same sequence steps by several times that.
- **A Web fix on the way:** `BiquadFilterNode.Q` is a gain in dB for the low-pass and the
  high-pass, not a quality factor. ADR 0044 set it to 0.707, which is +0.7 dB of resonance;
  Butterworth is -3.01 dB (`BUTTERWORTH_Q_DB`). The PC always used 1/√2.

## 2. Pausing a bus

### Context

A pause menu freezes the gameplay's sounds where they are while the UI's sounds and the music
keep playing. Only `pause_music` existed.

### Decisions

- **`pause_bus(bus)`, `resume_bus(bus)`, `bus_paused(bus)`.** Everything on the bus holds: one-shots,
  voices, loops, and a stream's decoder (nothing is drained from its ring). `resume_bus` goes on
  from the same sample. `Bus::Master` holds every bus. `voice_playing` stays true for a held voice.
- **A sound started on a held bus starts held** and plays when the bus is released.
- **A held bus sounds nothing, so it ducks nothing:** the mixer's "what is sounding" set leaves it
  out, and a held stinger doesn't duck the music.
- **Separate from `pause_music`.** `music_paused` keeps meaning "`pause_music` was called"; a track
  is held while either applies and released when neither does (the Web keeps the two reasons as two
  flags and reconciles them).
- **Not part of `BusSettings`:** a pause is a moment of the game, never a player's setting
  (`BusMixer::{set_paused, paused, held}` carry the arithmetic).
- **PC:** the mixer skips voices whose bus is held. **Web:** each playback on the bus pauses the way
  a music track does (sources stopped, buffer and offset kept, a stream's scheduled chunks kept) and
  all of them resume at one context time. **3DS:** `ndspChnSetPaused` on every channel whose bus is
  held, the call the music already used.
- **N64: refused.** libdragon's mixer has no pause: stopping a channel loses its place, and its
  channels are read from the cartridge by one wav64 cursor each. `audio_features().bus_pause` is
  false and the calls do nothing; a game that needs a frozen effect on the N64 stops the sound and
  starts it again.

## 3. The music's pan

`set_music_pan(pan)` and `music_pan()` place the music in the stereo field (-1..=1; NaN reads 0):
music that comes from an object in the scene. Every layer and a crossfade's tracks follow it and a
track started later starts there; a stinger stays centered. It is the same constant-sum gains as
`SoundParams::gains`, so it is the music channel's volume on the N64 and the 3DS, a per-voice gain
on the PC and the `StereoPannerNode` on the Web. `AudioFeatures::music_pan` is true on all four.

## 4. Filters on the consoles: measured, and left out

The N64's mixer is libdragon's: every channel is mixed on the RSP in one pass and the CPU never
sees a channel's samples, so the only place a filter can run is after the mix, on the whole output,
as the master's filter. The 3DS's DSP has a biquad per channel, but a bus is many channels that
come and go, and `ndspChnReset` clears a channel's filter on every start.

The CPU cost of the N64's only option, measured in ares (CI, once, with a throwaway probe that
is not in the tree: it ran a 60 Hz frame of output, 735 stereo samples at 44.1 kHz, through
direct-form I sections on the CPU, so the figures are per frame of 16.7 ms):

| Sections | `f32` | 32-bit fixed point (Q12) |
|---|---|---|
| one (a low-pass or a high-pass) | 1615 us (9.7 % of the frame) | 924 us (5.5 %) |
| two (a band-pass) | 3227 us (19.4 %) | 1889 us (11.3 %) |

For scale, `N64_COST` charges ~0.5 ms for an idle `poll` and ~0.26 ms for each 44.1 kHz VADPCM voice
(`PLATFORMS.md`): one fixed-point section costs the price of three or four voices, a band-pass of seven,
and the CPU already spends its frame on the mix's RSP wait. That doesn't fit a filter per bus and
only just fits one low-pass on the master, so the call is **no effect** on the N64. The probe would
also cost heap on the 4 MB tier, which has the least slack (a first version of this change, with the
probe in the self-test, ran that tier out of heap in CI). The 3DS needs no CPU for a DSP biquad, but
the DSP's filter is per channel and a bus is many channels that come and go. That decides the
pattern for a game that runs on the consoles:

- **A game asks `audio_features().filters(&kind)` and does without where it is false.** On the N64
  and the 3DS a filter is no effect: the call is ignored and reads back `None`. Underwater and the
  pause menu then rely on what every target can do (lower the music's bus volume, duck it, hold the
  gameplay bus where `bus_pause` says so).
- **`AudioFeatures::bus_filter` stays false there**, so a self-test and a game can tell. The
  `audio control` step holds each backend to it for all three kinds.

Not done: a master-only low-pass on the N64's output, and the 3DS's DSP biquads per channel. Either
would be a backend of its own that needs a console to hear it.

## 5. A wider pitch range

`AudioFeatures::pitch_min` and `pitch_max` say what a backend plays: the portable `PITCH_MIN`..=
`PITCH_MAX` (0.5..=2) by default and on the consoles, `PITCH_WIDE_MIN`..=`PITCH_WIDE_MAX`
(0.25..=4) on the PC and the Web. `SoundParams::rate_in(&features)` and
`AudioFeatures::clamp_pitch` clamp to it; `SoundParams::rate()` stays the portable range, which the
consoles still use. `VoicePool` reads the backend's range at every call, so a doppler shift or an
engine's pitch reaches 4× on the PC and is cut to 2× on the consoles; `Doppler::pitch` itself clamps
to the widest range. The PC's mixer already read samples at any fractional rate; the Web's
`playbackRate` takes the range. Streamed sounds and music still ignore pitch.

## 6. Ogg masters shipped as they are

A project whose sources are already Ogg Vorbis shouldn't have them encoded a second time: the second
generation loses what the first kept and gains nothing.

- **`decode_master` reads `.ogg`** (`Master::from_ogg`): the samples decoded (stereo averaged) and
  the file's bytes kept in `Master::ogg`.
- **`encode` ships the file** on the PC and the Web when the codec is `auto`, the sound is an Ogg
  master and the sound's rate is the master's: the `TSN2` payload is the source's bytes, the header
  carries its rate and its last granule as the frame count (the decoders average a stereo file to
  mono, as they do any Ogg). `Encoded::source_ogg` says so, `audio inspect` says why, and the SNR
  against the master is infinite.
- **Anything else bakes as before:** a codec the manifest names (`vorbis` asks for a quality, so it
  re-encodes; `pcm`), a `sample_rate` that differs from the master's, a WAV master. The consoles decode
  the Ogg and encode VADPCM and DSP-ADPCM from the samples.

## 7. Tests

- `crates/core/tests/audio.rs`: the defaults (nothing holds, pans or filters; the portable pitch
  range), the pitch range, filter edges and which stages they need, the arithmetic of a held bus.
  `crates/core/tests/voices.rs`: the pool keeps a pitch to the backend's range.
- `crates/platform-pc/src/audio.rs` (unit): the high-pass and the band-pass cut their sides and sit at
  -3 dB on their corners, retuning never clicks, a held bus is skipped and keeps its cursor.
  `crates/platform-pc/tests/audio_followups.rs`: a voice at 0.3 and at 3 lasts the expected time,
  `pause_bus` holds voices, loops and streams and `resume_bus` continues from the same sample (compared
  to an unpaused twin), a held bus ducks nothing, the music's pan, the filters through the trait.
- `crates/asset-pipeline/tests/audio_ogg_masters.rs`: an Ogg master's baked bytes equal the source, in
  the bake and through `encode`; only `auto` at the master's rate ships the file.
- **The `audio control` self-test step** (PC, browsers, ares, Azahar) holds each backend to its
  features for the three filter kinds, the pan and a held bus, plays a voice on a held bus to see it
  outlast its own length and go on, and, where the pitch range is wide, times 3× and 0.3×. The N64
  build keeps the read-backs (they hold its refusals) and leaves out the two behavioral phases, which
  can't run there.

## 8. The N64's memory

The 4 MB tier has the least heap slack (code in the ROM is heap it doesn't get), and a first version
of this change, which also timed the filters inside the self-test, ran it out of heap in CI. What is
left of the N64 build is smaller than `main`'s: the filter probe is out, the two behavioral phases are
not built for the N64, and `N64Audio::send` and the music's gains are single out-of-line copies (the
soft-float `send` was inlined at each of its five call sites). The self-test ELF links to 1 988 360
bytes against 1 992 264 on `main` (`mips64-elf-size`, same nightly), so the heap is 3.9 KB bigger,
not smaller.
