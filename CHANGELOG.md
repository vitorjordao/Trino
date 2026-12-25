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
