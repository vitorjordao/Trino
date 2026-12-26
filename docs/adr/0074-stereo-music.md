# ADR 0074: Stereo music and stingers on the PC and the Web

Status: accepted (December 2026). GitHub #197; §8 GitHub #297. Extends ADR 0021 (one mono master, a codec per
platform), ADR 0044 (music control) and ADR 0061 (the music's pan, Ogg masters as they are).

Until now every master was averaged to mono at the bake. That is right for a sound with a place in
the world and wrong for a mixed track: what the composer put on the left and on the right came out
of the middle. A stereo `[music.*]` master now keeps its two channels on the PC and the Web.

| | PC | Web | N64 | 3DS |
|---|---|---|---|---|
| stereo `[music.*]` (tracks, layers, stingers) | two channels | two channels | averaged | averaged |
| `[sounds.*]` | averaged | averaged | averaged | averaged |
| `AudioFeatures::stereo_music` | `true` | `true` | `false` | `false` |
| `music_voice`, `music_width` (§8) | `true` | `true` | `false` | `false` |

## 1. What stays mono

- **Sound effects, on every platform.** `play_sound_with`, the voice pool and scene sources pan a
  sound by where it is. A source with a width of its own has no answer to "where is it", and two
  channels would cost twice the memory for it.
- **The consoles.** The N64's and the 3DS's bakes take the same average, `(left + right) / 2`, and
  give the same bytes as before (`the_consoles_bake_a_stereo_master_byte_for_byte_as_its_average`).
  Their sample budgets (cartridge, mixer buffers, DSP voices) are why.
- **A stereo file whose sides are equal** is one channel stored twice. It bakes as mono, the bytes
  it always gave. So does a mono file. Neither costs anything more.

**`mono = true`** on a `[music.*]` entry bakes a stereo master as its average on the PC and the Web
too: the bytes a mono master gives, which is what every stereo track baked to before this ADR. The
default is the master's own channels. Two channels cost about twice the bytes (§5), so a project
with a download limit chooses per track. An Ogg master that ships as it is keeps its file's size
either way, and plays averaged. The key says nothing on `[sounds.*]` or on the consoles,
which are mono already.

## 2. The baked format: `TSN2` says the channels, no version bump

`TSN2`'s header has had a channel byte since ADR 0021, always 1, and the reader refused anything
else. It may now be 2. `frames` counts samples per channel; PCM16 payloads interleave left, right.

- A mono blob is byte for byte what it was, so nothing old needs to change.
- An old reader refuses a stereo blob by name instead of playing it at half speed.
- A folder baked before this change rebakes by itself: the bake record's version covers the
  pipeline's sources (ADR 0064).
- **The header says what plays, the payload what is stored.** They differ in one case: a stereo Ogg
  source shipped as it is (ADR 0061) under a mono header is averaged as it decodes. That is how
  such a file always played, and still how it plays under `[sounds.*]`. Under `[music.*]` the header
  now says 2, and the file still ships unchanged.

## 3. Interleaved in memory

Samples are interleaved (left, right) in the blob, the decoder, the PC's ring and its loaded clips.
The mixer reads both sides of a frame together, the ring moves whole frames (so a stream can never
come out of step with itself), and lewton and libvorbis' block API convert at the edge. Planes
exist in one place, where the browser asks for them: filling an `AudioBuffer`.

A position, a loop point, a seek and a fade are counted in frames everywhere. That is what keeps
synced crossfades and layers aligned whatever their channel counts.

## 4. A pan is a balance

`set_music_pan` on a stereo track turns one side down and leaves the other alone: at −1 the left
side plays as it was and the right is silent. It never moves a side into the other. The
alternative (mixing the far side across, so nothing is lost at full pan) changes the track's own
mix and can add two sides past full scale. The gains are the ones a mono sound already had
(`SoundParams::gains`), so a mono track's pan is unchanged.

**On the Web** this needs its own nodes. A `StereoPannerNode` given a stereo input adds the side it
turns down into the other one, which is the mix above. A stereo playback goes through a channel
splitter, a gain per side and a merger instead (`Place::Balance`). A mono one keeps the panner. That
node plays a centered mono sound at cos 45° on each side, where the PC plays it at 1; the stereo
gains take the same factor (`STEREO_CENTER`), so a stereo track is as loud against the page's other
sounds as it is on the PC.

## 5. What it costs

Two minutes at 44.1 kHz, Vorbis quality 6, measured on the PC (`audio_stereo_memory`, a synthetic
mix whose sides share a bass and differ in the rest):

| | mono | stereo |
|---|---|---|
| in the package (the encoded file) | 1.44 MB | 3.02 MB |
| resident, streamed (the default for music) | 1.44 MB | 3.02 MB |
| more while it plays | 0.37 MB | 0.51 MB |
| resident with `stream = false` (f32 at 48 kHz) | 23.0 MB | 46.1 MB |
| the same as PCM16, for scale | 10.6 MB | 21.2 MB |

- **Package:** about twice the mono file, since Vorbis at a quality spends bits per channel. A
  project short on download size lowers `quality`, or sets `mono = true`.
- **A streamed track** (the default for music) holds its encoded file and, while it plays, the ring
  and the decoder: the extra is the second channel's share, however long the track.
- **A track with `stream = false`** is decoded whole and doubles. Stream long tracks.
- `audio inspect` shows each platform's channels, and `audio report`, the memory plans and the
  editor count both.

## 6. Testing

Everything is read back sample by sample, no device needed:

- `crates/platform-pc/tests/audio_stereo.rs`: hard-panned tracks on their side only (loaded,
  streamed, WAV, Ogg), loops, a synced crossfade, layers, the balance, filters, a held bus, pitch.
- `crates/asset-pipeline/tests/audio_stereo.rs`: the consoles' bytes, both sides through every
  codec, `[music.*]` against `[sounds.*]`.
- `crates/platform-web/src/sound.rs` for the browser's decoder and gains, and the self-test's
  `stereo music` step, where the browser itself renders the graph offline.

## 7. Not done

Stereo sound effects and surround; a stereo track on the consoles; a width wider than the file.

## 8. A track as a voice, and the music's width (GitHub #297)

**`play_music_voice(music, &params, looped)`** plays a `[music.*]` asset as a voice. `play_stinger`
always plays at gain 1 and takes the music to 0.3, so a game with its own duck had it applied twice.
Three forms were open:

- *A `play_stinger_with` and a flag for no duck.* The volume would be fixed at the start; changing it,
  stopping it or asking whether it plays would each need another call beside the voices'.
- *The duck's level as a setting.* It gives no volume, and one global value would serve every stinger.
- *A voice over a music asset* (chosen). A voice already has a volume that moves, a bus, a hold, a
  position, an end to ask about and a way back from a lost device, and it never ducked anything. The
  call only looks the asset up in the other table; nothing in the mixer is new.

What follows from being a voice: `pause_music`, `stop_music`, the music's pan and its width leave it
alone; it counts against the voice limit; one asked for while there is no output device is over at
once (ADR 0075); a streamed one ignores the pitch. A `DuckRule` triggered by its bus still applies: it
is the game's. `play_stinger` is the code it was.

**`set_music_width(0..=1)`** keeps the average of the two sides and scales their difference: each side
becomes `own · (1 + w) / 2 + other · (1 - w) / 2`. At 0 that is `(left + right) / 2`, what
`mono = true` bakes; at 1 the other side's share is 0. It comes before the pan, so a narrowed track
is balanced as a mono one is panned. It holds for every layer, both sides of a crossfade and the tracks
that start later, which start at it.

- **PC:** a ramp of 10 ms per playing track. At width 1 the mixer skips the sum, and the output is the
  one before, bit for bit. A track that is held or waits for its time takes the width at
  once. (The pan has no ramp on the PC: it changes at the next buffer.)
- **Web:** `Place::Balance` has two more gains, each side into the other, at 0 with width 1. They glide
  with the pan's time constant (10 ms).
- **Consoles:** the trait's defaults. The bake already averaged their music, so there is nothing to
  narrow, and `play_music_voice` returns `None`: a game that needs a stinger there calls
  `play_stinger`. The caption wrapper and the self-test leave both calls out of the N64's image.

Tests: `crates/platform-pc/tests/audio_width.rs`, the lost device in `audio_device.rs`, and on the Web
the `stereo music` step over an `OfflineAudioContext`.
