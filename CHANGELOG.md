# Changelog

What changes for a project that updates the engine: behavior that is different without a change on
the project's side, and how to keep the old one. The notes of each release are in `docs/releases/`.

## Unreleased

### Changed

- **A stereo `[music.*]` master now bakes in two channels on the PC and the Web** (ADR 0074, GitHub
  #197). Before, it was averaged to mono without a word. The track sounds as its file does, and its
  baked bytes are about double, as are the samples it holds in memory (an `.ogg` that ships as it is
  keeps its file's size). To keep a track as it was,
  mono and at its old size, add `mono = true` to its entry in `assets/manifest.toml`. Sound effects,
  the N64 and the 3DS bake the same bytes as before.
- **On the PC, a sound that loads whole is kept in 16 bits** (ADR 0077, GitHub #269): half the
  memory. Its samples move by at most half a 16-bit step per voice, under hearing; the bytes are not
  the old ones, so a test that compares the mix bit for bit needs a new reference. Streams, the Web
  and the consoles don't change. Samples handed over with `upload_sound` or `upload_music` stay as
  they were given.
- **On the PC, a one-shot asked for while there is no output device is not born** (ADR 0075, GitHub
  #269): `play_sound`, `play_sound_with`, and `play_voice` without a loop, which answers a voice that
  has already ended. Before, they waited and came out all at once, or never. Loops and music still
  start and wait. A test that counts voices on a machine without a sound card (a CI runner) uses
  `PcAudio::new_offline`.
- **On the PC, a lost output device is opened again** (ADR 0075), and the sound goes on from where it
  was. Before, the game stayed silent until it was started again. This needs cpal 0.18.2.
- **With captions on, the music controls reach the backend** (ADR 0075 §4): a crossfade fades and
  `pause_music` pauses. Before, `Captions::wrap` cut the first and ignored the second. The N64 keeps
  the old way.
