# ADR 0077: Decoded clips in 16 bits on the PC

Status: accepted (2026-12-25). GitHub #269, item 5.

## Context

A sound that loads whole was kept as f32 at the device's rate: twice the memory of the 16-bit master
it was baked from, for bits no master had.

## Decision

- **`ClipDecoder` keeps every clip it decodes whole in 16 bits** (`ClipData::Pcm16`), effects and
  `stream = false` tracks alike, mono and stereo. The mixer reads either form with the same code
  (`Sample`); the conversion is one integer-to-float per sample read.
- **A clip has a scale** (`to_16`). A lossy codec's decode goes a little past full scale, and cutting
  it there would change a sound that is played turned down. Such a clip's range is stretched to its
  peak. Every other clip uses the full 16-bit range. The scale is multiplied into the voice's gains
  once a buffer. A sample that is no number (a damaged file's NaN or infinity) becomes silence and
  doesn't count for the peak: an infinite scale would silence the whole clip.
- **The error** is at most half a 16-bit step per voice at full volume (times the peak, for a clip
  that passes 1). No dither: it is 96 dB under full scale, and dither would add more noise than it
  hides.
- **Samples handed over as f32** (`upload_sound`, `upload_music*`) stay as they were given.
- **Streams don't change:** they hold the encoded file and an f32 ring.
- **The Web doesn't change:** an `AudioBuffer` is f32 by its specification, so 16 bits there would
  mean a new buffer for each play.
- **Reports follow** (`audio::decoded_bytes`): `audio inspect`, the memory plans and the editor count
  two bytes a sample on the PC and four on the Web.

## Testing

`crates/platform-pc/tests/audio_pcm16.rs`: eight voices at once, at their own volumes and pitches,
against the same clip in f32; the memory by `audio_stats`; a clip past full scale; a stereo track.
