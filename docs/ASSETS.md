# The asset pipeline

You author one master per asset. At build time the engine bakes it into the format each
platform needs, and your game refers to it by a logical path. This page is the overview;
the [add-asset](../.agents/skills/add-asset/SKILL.md) skill has every manifest field, and
the [blender-asset](../.agents/skills/blender-asset/SKILL.md) skill covers modeling.

## Masters, overrides and the manifest

```
assets/
  manifest.toml        every asset, under a logical path
  shared/              masters: sprites/, sounds/, music/, models/, fonts/, data/, particles/, impostors/
  n64/, 3ds/, pc/, web/ optional overrides: a file at the same path wins on that platform only
                       (the Web falls back to pc/ before shared/)
  materials/           *.material.ron (no manifest entry)
  impostors/           *.impostor.ron (impostor bake settings)
```

- The manifest declares each asset under a **logical path** (`sprites/hero`,
  `models/robot`). The handle is the FNV-1a hash of that path, computed the same way by
  the game at compile time, by the bake and by the platform loader:
  `SpriteId::from_path("sprites/hero")`. Renaming a path changes the handle.
- Kinds: `[sprites.*]`, `[sounds.*]`, `[music.*]`, `[models.*]`, `[fonts.*]`, `[blobs.*]`,
  `[scenes.*]`, `[particles.*]`, `[palettes.*]`. `[art]` sets the project's limits (texel density).
- **Resolution rule:** an override wins, else the shared master, else a bake error. A
  format the target cannot represent is also an error, never a silent fallback. The N64
  has no default sprite format (TMEM is 4 KB), so each sprite declares one
  (`formats = { n64 = "CI4" }`; also CI8, RGBA5551, I4, I8).
- **Per-platform models:** `assets/n64/models/...` and `assets/3ds/models/...` ship console
  low-poly variants under the same handle. A model listed with `platforms = ["pc"]` is not
  baked for the consoles, which load every model at boot. The Web takes the PC's choices
  where it has none of its own: a list naming `pc` bakes for the Web too, and an
  `assets/pc/` override wins on the Web unless `assets/web/` has one (issue #47).

## What gets baked

| Master | PC | N64 | 3DS | Web |
|---|---|---|---|---|
| PNG sprite | `TSPR` (RGBA8), plus the 3DS preview | libdragon sprite (`mksprite`) in the ROM's DFS | `.t3x` (`tex3ds`, any format above) in RomFS | KTX2 (Basis Universal) or `TSPR` in the pack |
| WAV sound or music | `TSN2`: Ogg Vorbis (or PCM16) | `wav64`: VADPCM (or Opus, PCM), loops baked in | `T3AU`: DSP-ADPCM (or PCM16) | `TSN2`: Ogg Vorbis (or PCM16) in the pack |
| `assets/audio.toml` (the project mix) | `TMIX` (`audio/mixer`) | `TMIX` | `TMIX` | `TMIX` |
| glTF (`.glb`/`.gltf`) or `.prim.ron` model | TMDL | TMDL | TMDL | TMDL |
| Font (PNG grid or TTF) | `TFNT` table and an atlas sprite | `TFNT` table and an atlas sprite (`mksprite`) | `TFNT` table and an atlas `.t3x` | `TFNT` table and an atlas sprite |
| Scene (`*.scene.ron`) | `TSCN` blob | `TSCN` blob, N64 variants | `TSCN` blob, 3DS variants | `TSCN` blob, Web variants |
| Particle effect (`*.particles.ron`) | `TPFX` with the PC cap | `TPFX` with the N64 cap | `TPFX` with the 3DS cap | `TPFX` with the Web cap (else the PC's) |
| `assets/quality.ron` + `trino.toml [pc.quality]` (the presets) | `quality/presets` text blob | nothing (fixed quality) | nothing (fixed quality) | `quality/presets` in the pack |
| UI screen (`ui/<name>.ui.ron`, no manifest entry) | `TUIL` blob `ui/<name>` | `TUIL` blob | `TUIL` blob | `TUIL` blob in the pack |
| String table (`assets/i18n/<lang>.ron`, no manifest entry; `[i18n]` optional) | `TSTR` blob `i18n/<lang>` + `i18n/languages` | `TSTR` blob (no pseudo-locales) | `TSTR` blob (no pseudo-locales) | `TSTR` blob in the pack |
| Story scene (`stories/<name>.story.ron`, no manifest entry) | `TSTO` blob `stories/<name>` | `TSTO` blob | `TSTO` blob | `TSTO` blob in the pack |
| Surface palette (`*.palette.ron`) | `TPAL` blob and one texture blob per layer | nothing (mean colors in the vertices) | nothing (mean colors in the vertices) | `TPAL` blob and layers in the pack |

`cargo xtask assets pc|n64|3ds|web` runs the bake alone. `cargo xtask build n64|3ds|web`
runs it as part of the build (the Web packs every asset of a game into one
`assets/<game>.pak`, fetched at boot), and the PC app bakes on start. With the editor open or
`cargo xtask watch pc` running, saving a master rebakes it and re-uploads it live.

**Only what changed bakes.** The PC app's start, `cargo xtask assets pc|web` and the watcher keep
a record beside the baked folder (`target/assets/pc.trino-record`,
[ADR 0064](adr/0064-bake-record.md)): an asset whose master, overrides, manifest entry and shared
inputs (a LUT, a font file, a graph's model) hold the same content is kept as it is, and the
folder ends byte for byte a clean bake's. To bake everything: `cargo xtask assets pc --full`,
`TRINO_BAKE=full` for a run of the game or of `cargo xtask assets`, or the editor's Assets ›
Reimport All (the editor doesn't read the variable). A rebuilt program also bakes everything once
when the project's cargo target folder is not the one beside its `Cargo.lock`, or a library of the
bake is a folder (`[patch]`, or `paths` in a cargo configuration). `paths` given on the command
line (`--config`) is not always seen: put it in `.cargo/config.toml`, or use `[patch]`.

## Texture formats

Each sprite and font atlas declares a format per platform
(`formats = { n64 = "CI4", 3ds = "ETC1", pc = "BC7" }`), or `"auto"`; a format the
platform can't represent is a bake error that lists the ones it can.

| Platform | Formats | Default |
|---|---|---|
| PC | `RGBA8`, `BC1`, `BC3`, `BC7` | `auto` |
| N64 | `CI4`, `CI8`, `RGBA5551`, `I4`, `I8` (TMEM is 4 KB), `auto` | none: declare one (fonts: `CI4`) |
| 3DS | `RGBA8`, `RGB565`, `RGBA5551`, `RGBA4`, `LA8`, `L8`, `A8`, `ETC1`, `ETC1A4` (`tex3ds -f`), `auto` | `auto` |
| Web | `KTX2-ETC1S`, `KTX2-UASTC` (Basis Universal, transcoded in the browser), `RGBA8`, `auto` | `auto` |

### `auto`, `quality` and `min_psnr` (ADR 0017 §6)

`auto` measures every format of the platform against the master and keeps the
**smallest one whose PSNR reaches the threshold** (same size: the higher PSNR; on the
N64, a format that fits TMEM first). Nothing is guessed from the content: an ETC1 of
an image with alpha, or an A8 of a colored one, simply measures low. The PC bake, the
3DS and N64 builds, `texture inspect`, `texture report` and the editor run the same
code, so they agree on every texture.

```toml
[sprites.sky]
file = "sprites/sky.png"
formats = { n64 = "RGBA5551" }   # PC and 3DS: auto
quality = "high"                 # low 30 dB, normal 35 (the default), high 40

[sprites.hud_icons]
file = "sprites/hud.png"
formats = { 3ds = "RGBA4" }      # an explicit format...
min_psnr = 38                    # ...checked: below 38 dB the bake fails
```

- **Threshold:** `min_psnr` when set, else `quality`. Above ~35 dB a change is hard to
  see, below ~25 dB it is obvious.
- **Explicit formats are the author's call:** only a texture with `min_psnr` checks
  them, and a miss fails the bake naming the formats that would pass and what `auto`
  would pick.
- **Not measured:** an N64 palette the master doesn't fit losslessly (`mksprite`'s
  quantizer is not modeled) and a BCn texture whose sides are not multiples of 4.
  `auto` never picks those.
- **Full alpha ramps** (soft glows in color) stay `RGBA8` at the default 35 dB: 4-bit
  alpha (`RGBA4`, `ETC1A4`) keeps about 33 dB. `quality = "low"` accepts them.

### PC: BCn (ADR 0017 §7)

| Format | Bits a texel | Keeps | Use it for |
|---|---|---|---|
| `BC1` | 4 | color in 4×4 blocks, 1-bit alpha | opaque art, hard cutouts |
| `BC3` | 8 | BC1 color + interpolated 8-bit alpha | masks, soft alpha |
| `BC7` | 8 | color and alpha, best quality | anything BC1 blurs |
| `RGBA8` | 32 | everything | sides not multiples of 4, gradients that need it |

- The PC bake writes the blocks (`<id>.bc`, `compressed` in the index); the master
  stays beside it, for the tools and the 3DS look. A package (`package pc`) has the one its
  profile draws: the blocks alone, or for `profile = "3ds"` the master and
  its 3DS preview ([ADR 0093](adr/0093-package-sizes.md)). The runner and the editor upload the blocks where the GPU samples
  BC (`TEXTURE_COMPRESSION_BC`, every desktop GPU) and the decoded blocks otherwise,
  so the picture is the same. `TRINO_BC=0` forces the fallback.
- BC4/BC5 (one and two channels) are not offered: wgpu has no texture swizzle to
  sample them as gray or white.
- A run with `TRINO_SMOKE_FRAMES` prints `TRINO_TEXTURES: textures= bytes= bc=
  bc_bytes= bc_supported=`: castle64's 31 textures take 19,904 bytes of VRAM instead
  of 147,712.

### Web: KTX2 (ADR 0017 §9)

| Format | Download | VRAM once transcoded | Use it for |
|---|---|---|---|
| `KTX2-ETC1S` | smallest (BasisLZ codebooks, often under 1 bit a texel) | BC1 / ETC2 RGB: ½ byte a texel; with alpha BC3 / ETC2 RGBA: 1 | most art: the download is what a page waits for |
| `KTX2-UASTC` | 1 byte a texel | BC7 / ASTC 4×4: 1 byte a texel | what ETC1S blurs (gradients, faces, UI) |
| `RGBA8` | 4 bytes a texel | 4 bytes a texel | sides not multiples of 4, pixel art that must stay exact |

- The bake writes `<id>.ktx2` beside the master (`ktx2` in the index); the pack and the
  groups' bundles hold the KTX2 in the master's place, so each texture once
  ([ADR 0093](adr/0093-package-sizes.md)). The page transcodes each texture
  once, with Binomial's transcoder, to BC on desktops, ETC2 or ASTC on phones, RGBA8
  where the GPU has none (`TRINO_ASSETS: … target=BC` in the console says which).
- `auto` (the default) keeps the smallest download that reaches the threshold: ETC1S,
  else UASTC, else RGBA8. Its PSNR is measured on the transcoder's own decode, the
  pixels a browser shows.
- `texture inspect|report --platform web`: `bytes` is the download, the memory share is
  the VRAM against `Caps::WEB` (1 GiB). castle64's 33 KTX2 textures and the rest pack
  into a 944 KB `trino.pak`.

### On the 3DS (ADR 0017)

| Format | Bits a texel | Keeps | Use it for |
|---|---|---|---|
| `ETC1` | 4 | color in 4×4 blocks, opaque | opaque art: terrain, walls, skies (8× less than RGBA8) |
| `ETC1A4` | 8 | ETC1 plus 4-bit alpha | foliage, decals, soft cutouts |
| `RGBA4` | 16 | 4 bits a channel | UI with alpha, flat-colored art |
| `RGBA5551` | 16 | 5-bit color, 1-bit alpha (≥ 128) | hard cutouts |
| `RGB565` | 16 | 5/6-bit color, opaque | opaque art without blocks |
| `LA8` | 16 | gray with alpha | gray masks with a shade |
| `L8` | 8 | gray, opaque | light maps, detail layers |
| `A8` | 8 | alpha; drawn **white** with that alpha | fonts, glows: masks tinted at draw time |
| `RGBA8` | 32 | everything | what nothing smaller keeps |

- Gray is the Rec. 709 luminance of the linear color, back to sRGB (what `tex3ds`
  computes). A fully transparent texel becomes 0 in every channel, so in `L8`/`ETC1`
  it is black.
- **The PC shows the result:** for each sprite whose 3DS format loses something, the
  PC bake also writes what the 3DS samples (`<id>.3ds.sprite`, `preview_3ds` in the
  index), and the PC's 3DS profile (`TRINO_SIM=3ds`, the editor's Game view in 3DS)
  draws it: ETC1 blocks and 4-bit banding appear on the PC as in Azahar. The preview
  equals `tex3ds`' output texel for texel for the uncompressed formats; ETC1 uses the
  pipeline's own encoder, within 0.1 dB of `tex3ds`' quality.
- `cargo xtask build 3ds` prints the linear memory the textures take, and what they
  would take as RGBA8, per format.

### On the N64

`auto` is opt-in (an N64 texture is sized for TMEM by hand). The pipeline models
`mksprite`: `I4`/`I8` keep a gray master's level, otherwise Rec. 601 luma × alpha
stretched to the full range, and the RDP samples **(i, i, i, i)**, so an intensity
texture is also translucent: right for glows and fonts, wrong for opaque gray art
(`auto` picks `CI8` there). `CI4`/`CI8` are measured only when the master fits the
palette losslessly after RGBA5551 truncation.
- **Masks in `I4`/`I8` are staged by their coverage** (`texture::n64::stage`):
  `mksprite` takes a gray master's red channel whatever its alpha, so a white glow
  became a solid white disc on the console (Solid Eleven's glow and rain, until
  2026-10-17). A font atlas is staged as its alpha; an all-gray sprite with alpha
  takes its color or its coverage, whichever previews closer. (i, i, i, i) still
  attenuates a white mask twice (about 20 dB): the engine has no IA format.

### Mipmaps on the PC and the Web (ADR 0043 §1)

`mipmaps = true` on a `[sprites.*]` entry gives the texture a mipmap chain: the halved
copies a GPU samples where the texture covers fewer pixels than it has texels. Use it on
textures that tile a floor, a sea or a wall seen from far: without it they shimmer in
moiré rings at grazing angles.

```toml
[sprites.water]
file = "sprites/water.png"   # both sides powers of two (else the bake fails)
mipmaps = true               # +33 % of its memory on the PC and the Web
```

- **One generator** (`trino_core::mip`): each level is the 2×2 mean of the one above in
  linear light, weighted by alpha, down to 4 texels on the smaller side. A one-texel
  black and white checker settles to sRGB 188 (half the light), not 128.
- **Alpha that is not opacity:** the weight keeps a transparent texel's color out of its
  neighbors. On an opaque surface whose alpha holds data (a height for `SurfaceLayers`, a gloss, a
  mask) every texel shows, and the weight drops the low ones from the smaller levels: a brick wall
  loses its mortar and turns lighter and flatter from afar. `mip_alpha = "data"` beside
  `mipmaps = true` takes the plain mean; `"opacity"` is the default. The bake can't tell by itself:
  a `SurfaceLayers` set is the game's code, so **set it on every layer texture that has a height in
  its alpha** (the editor: Assets › Texture › Mipmaps). Code that uploads its own pixels passes
  `MipAlpha::Data` to `PcRenderer::upload_sprite_mipmapped_with`.
- **PC:** the BC file carries every level (`<id>.bc` level after level); without BC, or
  with `TRINO_BC=0`, the chain is made at upload from the pixels. **Web:** the KTX2 file
  carries every level (Basis user mipmaps); the browser transcodes each one.
- **Who samples it:** bilinear 3D draws on the PC's native profile and the Web
  (`Caps::mipmaps`). 2D draws, `Point` draws and the PC's console profiles sample level
  0, so the HUD and the console looks don't change. The consoles bake one level.
- **A/B:** `TRINO_MIPS=0` (or `PcRenderer::set_mipmaps(false)`) samples level 0
  everywhere.

### Data maps: normal, orm, height, mask (ADR 0121)

```toml
[sprites.wall_n]
file = "sprites/wall_n.png"
kind = "normal"              # directions, green up (glTF, Blender); flip_green = true for DirectX's

[sprites.wall_orm]
file = "sprites/wall_orm.png"
kind = "orm"                 # occlusion, roughness, metal in red, green, blue
```

Without `kind` a texture is a color, and its bytes are what they were. A data map's numbers are
read as they are (no sRGB anywhere), its levels are made by its kind (a normal map's stay
directions), and it always has them: powers of two, no `mipmaps = false`. The PC gives a normal
map BC5, a height BC4 and a packed map BC7 (a mask too, unless it has red alone: a gray control
weighs three slots); the Web linear KTX2 (UASTC). `auto` judges
a normal map by its angles (`quality` low 2, normal 1, high 0.5 degrees on average, twice that on the
Web, or `max_angle`) and the others by their worst channel (low 25, normal 30, high 35 dB, or `min_psnr`). The N64 and the 3DS bake none of them: put the
maps' shade in the color there with `bake_light` on the **color** sprite. A surface is shaded by
them through `maps:` in a material file, `[models.x] maps` for a glTF's materials, or
`Renderer::surface` in code. `cargo xtask texture normal-from-height` and `pack-orm` make them.

### Checking textures

- `cargo xtask texture inspect sprites/x [--platform 3ds|web] [--json]`: per platform the
  format (and why `auto` chose it), every candidate with its bytes and PSNR, and the
  share of TMEM (N64), texture memory (3DS) or VRAM (PC, Web; the Web's bytes are its
  download). PSNR is computed on colors
  premultiplied by alpha, so invisible texels don't count. With devkitPro installed,
  the 3DS line also decodes the real `tex3ds` output.
- `cargo xtask texture report [--platform pc|n64|3ds|web] [--json]`: every texture of the
  project, biggest first, with per-platform totals against RGBA8; it fails when any
  texture fails its format or its `min_psnr`.
- The editor: select a sprite or font in **Assets**: its texture inspector shows the four
  platforms side by side, the decoded previews, the candidates, and writes format,
  `quality` and `min_psnr` back to the manifest.

## Audio: a codec per platform, streaming, buses (ADR 0021)

One WAV master (16-bit or float, mono or stereo) bakes to what each platform plays best.
A stereo `[music.*]` master stays stereo on the PC and the Web
([ADR 0074](adr/0074-stereo-music.md)), about twice a mono track's bytes, unless its entry says
`mono = true`; on the consoles, and for every `[sounds.*]`, it is
averaged to mono:

| Platform | `auto` | Other codecs | Decoded by | Streams from |
|---|---|---|---|---|
| PC | Ogg Vorbis | `pcm` | the CPU (lewton) | RAM: the encoded file, a decoder thread fills a ring |
| N64 | VADPCM (`wav64`) | `opus`, `pcm` | the RSP (libdragon's mixer); Opus: CPU + RSP | the cartridge (every `wav64` does) |
| 3DS | DSP-ADPCM (`T3AU`) | `pcm` | the DSP, in hardware | RomFS, chunk by chunk into rotating wave buffers |
| Web | Ogg Vorbis (the PC's choice) | `pcm` | wasm (lewton) | RAM: the Ogg bytes, decoded in chunks scheduled 1 s ahead |

```toml
[music.theme]
file = "music/theme.wav"
loop = true
stream = true                  # music streams by default; sounds load whole
codec = { n64 = "vadpcm", 3ds = "dspadpcm", pc = "vorbis" }  # or "auto" (the default)
quality = 6                    # Vorbis quality 0..10 (default 6)
sample_rate = { n64 = 22050 }  # resample per platform (default: the master's; N64 at most 44100)
mono = false                   # true: a stereo track baked as mono on the PC and the Web too
bus = "music"                  # music (default for [music.*]), sfx (sounds), voice, ambience, ui
```

A master can be a `.ogg` (Ogg Vorbis) as well as a WAV, for a project whose sources are already
lossy. With `codec = "auto"` the PC and the Web ship the file's bytes unchanged (the baked `TSN2` holds
the source file: nothing is encoded a second time), at the master's own sample rate; `codec =
"vorbis"` (a quality to hit), `"pcm"` or a different `sample_rate` bake from the decoded samples as for
a WAV, and so do the consoles. `audio inspect` says "shipped as it is" and reports an infinite SNR.

A codec a platform can't play is a bake error that lists the ones it can; the Web takes the
PC's value when it has none. **Sizes:** VADPCM and DSP-ADPCM are about 28% of PCM16 at any
quality; Vorbis q6 is 18–30% on music. **Fidelity** (SNR of what plays against the master,
`cargo xtask audio report`): the ADPCMs keep 30–35 dB on music and tones, 24–25 dB on
noise (splashes, crowds); Vorbis spends its bits by audibility, so its waveform SNR (27–41 dB
on music, 15–20 dB on noise) understates how it sounds. Listen with `audio preview`.

**On the N64** the bake writes the `wav64` itself: VADPCM with Trino's encoder (the one
`audio inspect` and `preview` measure; libdragon's `audioconv64` clipped loud masters —
castle64's theme at 7.6 dB SNR, 30.8 dB now, same bytes) and raw PCM16 for `pcm`. Only
`opus` goes through `audioconv64` (`--wav-compress 3`, always 48 kHz). Masters above
44.1 kHz bake at 44.1 kHz, the mixer's channel limit. Every length becomes whole 16-sample
blocks, the only loops libdragon's VADPCM plays: a one-shot gains up to 15 samples of
silence, a loop drops up to 15 (one shorter than 16 repeats until it fits). An Opus asset
links libopus into the ROM (+99 KB) and raises every channel's rate limit to 48 kHz; a
project without one pays neither. At 60 Hz a 44.1 kHz VADPCM voice costs ~0.26 ms of the
frame and an Opus track ~4.6 ms (`audio inspect` quotes it), so keep Opus for long music
where ROM space matters.

**Streaming** keeps memory flat however long the track: the PC holds the encoded file and
~370 KB while it plays (a 10-minute track: 739 KB encoded instead of 115 MB of floats), the
Web the Ogg bytes and about 1 s of decoded chunks (a stereo track holds
a file about twice the size, ~510 KB while it plays on the PC, and two channels of chunks on the
Web), the 3DS three 8 KB wave buffers, the N64
~1 KB per open `wav64` and the mixer's sample buffer per playing channel (48 KB for a
44.1 kHz track).

**What doesn't stream** is decoded and resampled to the device's rate when it loads. The PC
decodes the boot group's sounds on the thread budget's workers (`TRINO_THREADS`), then hands
them to the mixer in the baked order; the clips are the same on any thread count.

**Buses and the mix.** Every sound plays on a bus (`Bus::Master`, `Music`, `Sfx`, `Voice`,
`Ambience`, `Ui`): its manifest `bus`, or `SoundParams::on(bus)` per call. Gain is master ×
bus × ducking; each bus has a mute. `assets/audio.toml` sets each bus's starting volume and the
duck rules (the editor's Mixer panel writes it, keeping the comments at the top and right
above each table; `cargo xtask audio mix` validates it):

```toml
version = 1
[buses]
music = 0.8
[[duck]]
trigger = "voice"     # while anything plays on the voice bus...
target = "music"      # ...the music ducks to 0.4, in 150 ms, back in 300 ms
level = 0.4
attack_ms = 150
release_ms = 300
```

A bus can be **filtered** (`Audio::set_bus_filter(bus, Some(BusFilter::LowPass { cutoff_hz }))`,
`HighPass`, or `BandPass { low_hz, high_hz }` for a small radio: both ends cut) and **held**
(`Audio::pause_bus(Bus::Sfx)` freezes the gameplay's sounds, loops included, while the UI bus and the
music play on; `resume_bus` goes on from the same sample). Both are the PC's and the Web's; the 3DS
holds a bus too, the N64 does neither, and `audio_features()` says which: a game checks
`filters(&kind)` and `bus_pause` and does without (ADR 0061). `set_music_pan` places the music in the
stereo field on every target.

On the PC and the Web a stereo track has two more calls
([ADR 0074 §8](adr/0074-stereo-music.md)). `play_music_voice(music, &params, looped)` plays a
`[music.*]` asset as a voice: a stereo stinger at your volume that ducks nothing, for a game that
ducks its own music (`play_stinger` always takes the music to 0.3). `set_music_width(0..=1)` narrows
the music: 1 is the file, 0 its average on both sides, on every layer and through a crossfade. The
consoles do neither: ask `audio_features().music_voice` and fall back to `play_stinger`.

The player's own volumes come from the game (`Audio::set_bus_volume`/`set_bus_muted`, e.g.
an options menu): the PC keeps them per game in `target/save/<save_name>.audio`; console games
that want them across power cycles store `BusSettings::to_bytes()` (4 bytes) in their save.

**Checking audio:** `cargo xtask audio inspect music/theme [--platform n64] [--json]` (codec
and why, bytes against PCM16, SNR, RAM resident and while playing, who decodes it),
`cargo xtask audio report` (biggest first, totals per platform) and `cargo xtask audio preview
music/theme` (each platform's decoded result as a WAV, next to the master; the N64's Opus only
decodes on the console). The editor's Assets › Audio inspector shows the same numbers and
plays each platform's version.

## Groups, compression and memory (ADR 0022)

Every asset is in the `boot` group unless it names others. `boot` loads at boot and stays;
any other group loads when the game asks (`platform.load_group(GroupId::from_name("level1"))`,
polled each frame until `Ready`; its `progress` drives a loading bar) and frees its memory on
`unload_group`. Handles never change, and drawing an asset whose group is not loaded draws
nothing (counted as `not_loaded` in the frame stats).

```toml
[groups.boot]                        # optional: compress boot on the consoles
compression = { n64 = 1, 3ds = "lz4" }

[groups.level1]                      # loaded on demand; default N64 level 1, LZ4 elsewhere
[groups.level2]
compression = { n64 = 2 }            # aPLib: smaller, slower to decode

[models.boar]
file = "models/boar.glb"
groups = ["level1", "level2"]        # loaded once, freed with the last of them

[memory]                             # what is not the assets' (defaults measured in ares/Azahar)
reserve = { n64 = "2.2M" }
game = "256K"                        # the game's own heap
```

- **Bundles:** each group but `boot` bakes to `groups/<name>.tbnd` per platform (Web:
  `trino.<name>.tbnd` beside the pack, downloaded the first time the game loads it).
- **A group that failed** (`LoadState::Failed`: on the Web a dropped connection, an HTTP error or a
  bundle that arrived damaged) stays failed, and asking for it again changes nothing. To try again,
  unload it and load it, in the same frame if you like, when the player asks or after a pause:

  ```rust
  if platform.group_state(LEVEL) == LoadState::Failed && retry {
      platform.unload_group(LEVEL);
      platform.load_group(LEVEL); // on the Web: a new download, past the browser's cache
  }
  ```

  The engine sets no limit of its own: without the pause (`retry` true on every frame), a game
  sends up to 60 requests a second while the server fails, and downloads the whole bundle each
  time if the server's copy is the damaged one. Wait a second or more, longer after each failure.

  A group that loaded well is not downloaded again in the same page: its bundle's bytes stay in
  memory after `unload_group`.
- **Compression:** N64 levels are libdragon's `mkasset` levels (0 none, 1 LZ4, 2 aPLib,
  3 Shrinkler); sprites are compressed by `mksprite` itself and `wav64` files stream as they
  are. The 3DS, the PC and the Web take `"lz4"` or `"none"`; the 3DS decodes on its worker
  core. `boot` is compressed only on the consoles (the 3DS packs it into `groups/boot.tbnd`);
  castle64's and Solid Eleven's DFS and RomFS are 21–31 % smaller with boot at N64 level 1 /
  LZ4 (ADR 0022 §3).
- **Scenes:** a scene's `requires` (default `["boot"]`) lists the groups it needs loaded, and
  a portal cell can name the groups its contents come from (`cell(size: …, groups: ["cellar"])`):
  `trino_core::CellGroups` keeps those of the rooms in view, and one doorway further, loaded.
- **Live reload** (`cargo xtask watch pc`) re-uploads changed `boot` assets; a grouped asset's new
  bytes are in its rebaked bundle and show the next time its group loads. The editor's play
  mode loads every asset, so it shows all edits at once.

**Checking memory:** `cargo xtask assets report [--platform n64] [--tier base] [--json]` prints
each console tier's RAM split (engine reserve, game, the rest for assets), every group's
assets, RAM and baked size, and each scenario (boot, boot + each group, each scene) against
the budget. `cargo xtask assets check` fails when a scene draws an asset none of its groups
loads, names an undeclared group, would not fit a tier, or cannot be read or baked. `cargo xtask assets group
models/boar level1 [level2…]` sets an asset's groups (declaring new ones; `boot` alone
removes the key). Strict mode (`TRINO_STRICT=1` with an N64 or 3DS profile) panics on a load
past the console's RAM. The editor shows the same numbers in its Memory tab, filters the
Assets panel by group (drop a tile on a chip to move it), and picks a scene's `requires` and a
cell's groups in the inspector.

## Models: glTF to TMDL

TMDL is the engine's portable mesh format: positions, normals, vertex colors, and
optional sections for UVs and a texture (`TXUV`, `TXID`), bounds (`BNDS`), a skeleton
(`SKEL`), clips (`ANIM`, or compressed `ANMC`), smooth-skin weights (`SKW2`, or `SKW4` on the PC and the Web), color slots
(`SLOT`), foot IK chains (`IKCH`), root motion (`ROOT`), timeline events (`AEVT`),
submeshes (`SUBM`, several materials per model), model markers (`MRKR`) and per-joint boxes
(`JBND`), a palette's surface, dirt and occlusion per vertex (`SURF`, PC and Web), what shakes in
the wind (`FLUT`), the share of a parallax left to the march under `relief_edges` (`RLFW`, PC
and Web) and a second texture coordinate (`UV2 `, PC and Web: a decal's receiver's, for the march
under it).
New data goes into new sections; unknown tags are skipped.

- **Markers (glTF empties):** a named empty (Blender: Add > Empty) is baked as a marker
  with the joint it follows and its matrix in that joint's space at the rest pose: a hand
  socket, a hinge, a pin. A node counts when it has a name and no mesh, no camera and no
  mesh below it; with a skin it must not be a bone either (nor hold one: the armature
  object is not a marker). Names are unique, at most 63 bytes; at most 64 a model. A model
  without empties bakes byte for byte as before. In game code:
  `renderer.marker_world(model, "hand_r", anim, &transform.matrix())` is the marker's world
  matrix for the draw's `AnimRef` and model matrix (its position: `.transform_point(Vec3::ZERO)`);
  `joint_world(model, joint, anim, &matrix)` is a joint's. Both read the pose the renderer
  draws with (layered poses, foot IK), headless runs included. Animated empties are not
  followed: a marker keeps its rest-pose matrix in its joint's space.
- **Joint boxes (`joint_bounds = true`):** opt-in per model, an AABB for each joint that
  owns vertices, in the joint's own space at the bind pose, for hit tests against a part
  and "is the head inside the frame" checks: `renderer.joint_bounds(model, joint)`, moved
  with `joint_world`. A smooth-skinned vertex counts for its heaviest joint.
- `cargo xtask model inspect models/<name>` lists both (`--joint-bounds` asks for the boxes
  on a raw file).

- **Handedness (`mirror_x = true`):** glTF is **right-handed** (+Y up, +Z toward the
  viewer in Blender's Front view), while Trino's world is **left-handed** (+X right, +Y
  up, +Z forward). By default (`mirror_x = false`, kept for existing projects) the bake
  copies glTF coordinates as-is, so a model draws mirrored left-to-right. Setting
  `mirror_x = true` on `[models.<name>]` applies the X reflection `S = diag(-1, 1, 1)` at
  bake time so the model draws exactly as Blender shows it:
  - positions and normals negate X (`v' = S·v`, `n' = S·n`), and each triangle swaps its
    second and third indices so face normals and front-face culling match;
  - joint inverse-bind matrices conjugate as `M' = S·M·S`;
  - joint rest and clip transforms mirror translation (`t' = (-tx, ty, tz)`) and
    quaternions (`q' = (x, -y, -z, w)`), leaving scale unchanged;
  - derived bake data — bounding spheres (`BNDS`), root motion (`ROOT`), baked AO and
    collision meshes (`collision = "visual" | "auto-hull" | "models/x_col.glb"`) — follows
    the mirrored mesh. Foot IK chains (`ik`) name joints, so they follow too. The model's
    impostor goes stale (`cargo xtask impostor check`) and re-bakes from the mirrored mesh.
  - Each `[models.*]` entry bakes on its own: give the key to every level of a LOD chain
    and to every console variant of a mirrored model.
  - A fake object (`.prim.ron`) is built in the engine's frame and ignores the key. A
    pose exported with `cargo xtask model pose` is written already mirrored and is
    declared without it.
- Color is baked into the vertices by default (from `COLOR_0`, else the base-color
  texture at the vertex UV, else the base-color factor). `COLOR_0` is linear and the bake
  converts it.
- A model can keep one small power-of-two texture instead (`texture = "sprites/x"`),
  which must fit TMEM on the N64.
- Animation is a rigid skeleton (at most 32 joints, each vertex follows one), with
  opt-in smooth skinning (`skinning = "smooth"`, two weights) for meshes that must bend.
  Clips are sampled at `anim_fps`.
- The PC and the Web take a bigger skeleton ([ADR 0055](adr/0055-skeleton-tier.md), issue
  #178): up to 128 joints, and with `skinning = "smooth4"` four weights per vertex (TMDL
  `SKW4`). The same manifest entry bakes everywhere that fits: a console bakes the two
  strongest weights of a `smooth4` model of at most 32 joints, and **refuses** a bigger
  one, naming the model, the limit and the variant key. Bake the big model for the PC and
  the Web only (`platforms = ["pc", "web"]`) and give each console a reduced model as a
  per-platform variant (`platforms: { n64: (model: "models/x_low") }` on the scene entity,
  ADR 0009). Layer masks of an animation graph name joints up to 127 (`TANG` v4).
- Color slots (`_SLOT` in glTF) let one model be recolored per draw with
  `ModelParams::palette`.
- **Several materials per model** (`submeshes = true`, issue #177,
  [ADR 0059](adr/0059-tmdl-submeshes.md)): by default every glTF material of a model merges
  into one batch. With `submeshes = true` on `[models.<name>]` each material is its own
  *submesh*, an index range of the same vertices (TMDL `SUBM`: up to 8 ranges of 36 bytes,
  `first_index`, `index_count`, `texture`, `material`, an opacity flag and a bounding sphere;
  ranges ascend by glTF material index, the default material last, and one material's
  primitives merge). `textures = { wall = "sprites/brick", "#1" = "sprites/tile" }` bakes a
  texture per material, keyed by the material's name, `#<index>`, or `#default` (a primitive
  with no material); a material left out takes `texture`, else its vertex colors.
  `maps = { wall = { normal = "sprites/wall_n", orm = "sprites/wall_orm" } }`, by the same
  keys, is what an entity without a material shades that submesh by on the PC and the Web
  ([ADR 0121](adr/0121-surface-maps.md)); `model inspect` lists the maps the glTF's materials
  name. A model
  baked without the key is the blob it always was, byte for byte; with one material used no
  section is written. `cargo xtask model inspect` lists the ranges (triangles, material,
  texture, opacity). Drawing: `ModelParams::submesh` (0 = every range, `n` = range `n - 1`
  alone, `only_submesh(i)`) and `Renderer::draw_model_submeshes(model, matrix, material,
  params, &[SubmeshSurface])`, one surface per range; a scene entity sets
  `materials: ["materials/wall", "materials/roof"]` on its `model` (one material file per
  range, `""` keeps the entity's `material`). Every platform draws one batch per range
  (PC and Web: one GPU stream, or one instanced call, per range; 3DS and N64: one resident
  copy and one draw per range), the shadow is cast once for the whole model, and `scene
  budget` counts a draw per range. A scene with such an entity bakes to TSCN v12 (below).
- Clip data (issue #65, [ADR 0034](adr/0034-animation-graphs-and-clip-data.md), the
  `animation` skill): `events.<clip> = [{ at = 0.25, name = "foot_l" }]` (`sfx:x` carries
  `sounds/x`; `face:<expr>:<weight>[:<seconds>]` drives facial expressions), `root_motion = ["walk"]` (the root's ground motion leaves the clip for a
  track the game moves the entity by), `anim_compression = true` (error-bounded keyframe
  tracks: the strider's clips 42 → 6 KB), `ik = { pelvis = "hips", left = [hip, knee,
  foot], right = [...] }` (joint names, for foot IK).
- Helper joints and spring joints (issues #396 and #399,
  [ADR 0114](adr/0114-helper-and-spring-joints.md), the `animation` skill): evaluated in
  order **graph → layers → foot IK → helpers → springs**.
  - **Helpers** (`TMDL HLPR`, PC and Web only; consoles omit the section):
    `[models.<name>.helpers]` maps a helper joint name to either
    `{ kind = "twist", from = "<joint>", axis = "x|y|z", share = 0.5 }` (swing-twist share
    about one local axis) or `{ kind = "bend", from = "<joint>", at = [[deg, [cm, cm, cm]],
    ...], scale = [[deg, [sx, sy, sz]], ...] }` (optional `scale`). `humanoid_helpers = true`
    populates ready-made rules for any present VRM 1.0 helper joints (`twist_forearm_l/r`,
    `twist_upperarm_l/r`, `help_elbow_l/r`, `help_knee_l/r`, `help_wrist_l/r`,
    `help_shoulder_l/r`); explicit rules win. `mirror_x` mirrors bend X offsets.
  - **Springs** (`TMDL SPRG`, every target except the N64): `[models.<name>.springs]` maps a
    chain name to `{ chain = "cloth_back_*" | ["a", "b"], stiffness = 0.6, gravity = 0.3,
    drag = 0.4, radius = 3.0, follow = 1.0, collide = ["legs"] }` (`radius` in cm; `follow`, 0 by
    default: the share of the clip's movement it goes along with at once and of the walk its drag
    is against — 1 for a coat its clip already carries over the legs, or a run blows it into them; `*` matches every
    non-branching chain), and `[models.<name>.colliders]` maps collider group names to lists
    of `{ capsule = ["jointA", "jointB"], radius = 8.0 }` or `{ sphere = "head", radius =
    9.0, offset = [0.0, 2.0, 0.0] }` (radii and offsets in cm). Bad joint or group names fail
    the bake and list candidates. `Caps::max_spring_chains` caps active chains per character
    (PC/Web 16, New 3DS 4, 3DS 2, N64 0). Models without these keys bake byte-identically.

- Faces (issue #397, [ADR 0117](adr/0117-faces.md), the `animation` skill): authored as
  `assets/art/<name>.face.ron` (model, PC/Web rest-space joint `poses`, `gaze` eye/lid
  joints, console `eyes`/`mouth` sprite maps, automatic `life`, cull `distance`) and baked
  automatically into `face/<name>` (`TFAC` v1, riding `ui::bake` — no manifest entry
  needed). The Web bake keeps poses only, the N64 and 3DS bakes keep cells only (targeting
  `<= 32x32` CI4 per cell on N64 TMEM), and the PC bake keeps both so console simulation
  profiles and the editor's side-by-side Face panel draw the console cells. Validate with
  `cargo xtask face check [name] [--json]` and preview with `cargo xtask face shot <name>
  [--expr joy=1,a=0.5] [--look yaw,pitch] [--sheet]`.

- Collision (issue #66, [ADR 0035](adr/0035-physics-2.md)): `collision = "models/x_col.glb"`
  (a simplified master), `"visual"` (the visual mesh's own triangles) or `"auto-hull"` (its
  convex hull) bakes the `collision/<name>` blob (`TCOL`: triangles and a BVH) on every
  target, whatever the model's per-platform variants. A scene collider
  `Mesh("models/<name>")` uses it; `Caps::max_collision_tris` (N64 4096, 3DS 16 384) bounds
  a level's total, and `cargo xtask physics check` holds a scene to it.

### Bending a character

`cargo xtask model bend <models/x|file> [--platform p] [--clip c | --range [file]] [--pair a:b]
[--sheet out.png] [--json] [--strict]` poses a baked character with the engine's own skinning
and that platform's weights (four on the PC and the Web, two or one on the consoles), and
measures what breaks. It changes nothing in the model.

- **What it tries:** a range of motion (`crates/asset-pipeline/src/bend/humanoid.rom.ron`, by VRM 1.0 joint names,
  each joint alone in four steps, a fist and an arm twisted whole), every frame of every clip, and the
  crossfades between every two clips. What it samples or skips, it says. A rig with other names
  has a file of its own: `bend = { range = "art/x.rom.ron" }`, or `--range file`.
- **What it measures:** the narrowest cut across a limb against the same cut at rest, triangles
  turned inside out, squashed or stretched, borders that touch at rest and part, how deep a named part
  goes into another, and feet under or over the ground.
- **The floor:** halfway between two joints an angle t apart, linear blending leaves
  cos(t / 2) of a bent limb's width and cos(t / 2)² of a twisted one's area. It is printed beside
  each measure. At the floor, more loops do not help: a helper joint or less range does.
- **`--sheet`** draws the worst pose of each joint from two sides, what broke in red.
- **`--strict`** exits with 1 when something fails.

A model's own settings are in the manifest. The bake does not read them:

```toml
[models.lamplighter]
file = "models/lamplighter.glb"
bend = { pairs = [["coat", "*Leg"]], airborne = ["jump"], limits = { reason = "the coat's hem is loose", max_penetration = 0.01 } }
```

A pair names submesh materials (with `submeshes = true`), joints or globs of them: the first
must not go into the second. `airborne` lists the clips that may leave the ground. `limits`
needs its `reason`. Poses made by game code (IK, ragdolls, `push_joint_pose`) are not tested.

In Blender, `bend_quads(obj, arm, pose)` (`tools/blender/bend_tools.py`) says what a pose does to
the quads: how far their corners change, and the share left with one under 30° or over 150°.

## Animation graphs

`assets/anim/<name>.anim.ron` (no manifest entry) bakes to the blob `anim/<name>` on every
platform whose bake has the graph's model: states (a clip, or a 1D blend space over a
float parameter), parameters (floats, bools, triggers) and transitions with conditions.
`cargo xtask anim check` validates it against the model's clips on each platform; `anim
simulate --script` plays it headless. Format and semantics: ADR 0034, the `animation`
skill.

**The gate:** `cargo xtask model inspect <file|models/x> [--submeshes] [--anim] [--compressed] [--topology] [--strict] [--profile bends|rigid|prop] [--json]` bakes a model exactly
like the engine and reports triangles, joints, clips, bounds, topology and the estimated N64 cost
per draw. On the N64 the budget is CPU and RSP time, not a triangle count.

### Clips between characters (issue #395)

Skeletons with the standard humanoid's names
([`crates/asset-pipeline/src/humanoid.skeleton.ron`](../crates/asset-pipeline/src/humanoid.skeleton.ron), VRM 1.0's; tools read it,
no target gets it) share clips, graphs and masks. `model inspect` prints
`humanoid: yes, 22 of 22, fingers 30 of 30`, or the joints missing. `cargo xtask anim fit <clip>
--from <models/a|file.glb> --to <models/b|file.glb> [--out x.glb]` writes a clip of one into a copy
of the other, fitted to its proportions, and prints how far the feet still slide
([ADR 0116](adr/0116-standard-humanoid.md), the `animation` skill).

**Baked topology check:** `model inspect` welds vertices by position (so hard edges and UV seams
never look like holes) and checks open borders, edges with three or more faces, disconnected
islands, sliver triangles, doubled triangles (same vs. opposite winding) and inconsistent
neighbour orientation, printing a one-line summary by default and every finding with `--topology`
(what the profile calls an error fails with `--strict`). `prop`, for anything that does not bend:
holes, extra islands and doubled triangles are errors, the rest warnings. `rigid`, for characters of
rigid parts: islands are fine and so is an open end hidden inside another part of the same model;
edges with three faces and flipped neighbours are errors too. `bends`: every check is an error,
slivers too. Two-sided cards are a warning in all three. Without `--profile` or the manifest's, a
model with no skeleton is a `prop`, a rigid skeleton `rigid`, a smooth one `bends`. A manifest entry
may declare `topology = { profile = "rigid", allow = ["open-borders"], reason = "..." }`: only
`model inspect models/<name>` reads it, `allow` needs a `reason`, and it changes no baked byte and
bakes nothing again. `xtask/tests/model_topology.rs` holds every shipped model to it, and fails on
an `allow` that is no longer needed.

**Engine renders of a single model:** `cargo xtask model shot <file|models/x> [--platform pc|n64|3ds|web] [--view front,side,back,three_quarter,top|az:el] [--camera x,y,z:tx,ty,tz:fov] [--size WxH] [--clip C --time S] [--material M] [--background r,g,b] [--out file.png] [--json]`
draws one model alone with the engine's own headless `PcRenderer` (the exact `scene shot` path,
byte for byte identical to a single-model scene), framing the model's posed bounds from `+Z` for
`front` and stitching multiple views side by side into one PNG (default `target/model-shot/<name>.png`).
A file given by path is baked with default options, a `models/<name>` with the manifest's.
`--json` reports the camera, scale (`meters_per_pixel`) and bounds of each view; `--camera` takes
that camera back. On the N64 and the 3DS the picture is the console's size, whatever `--size` says.
`scene shot --time <seconds>` draws a scene's clips at the same moment.

**What a surface is made of:** `cargo xtask scene shot <scene.ron> --view <view> [--range near,far] [--probe x,y].. [--json]`
draws the scene under a debug view (`base`, `normals`, `depth`, `gloss`, `metal`, `occlusion`, `masks`,
`lod`, `batches`, `overdraw`, `wire`; [ADR 0119](adr/0119-debug-views.md)). `--range` is the depth's, in
meters. `--json` has the legend and, for each `--probe` pixel, `value` (the view's numbers) and `text`.
On the N64 and the 3DS there are `base`, `masks`, `lod` and `wire`.

**Intake for outside models (issue #403):** `cargo xtask model intake <file.glb> [--as prop|character] [--height <metres>] [--json]`
measures a downloaded or generated model without touching the file or the repository: size, axis,
scale, triangles, islands, open borders, inner faces, doubled faces, slivers (after welding),
textures (count, size and memory per target), skeleton (joints, names, weights and the standard
humanoid check), per-target cost and the thresholds used. It ends with one verdict and its
one-line reason: `ready` (passes its profile as is), `far` (rigid only, with the 1080p and 240p
distances where one pixel covers the worst defect), `clean` (repairs a script can do), `shape`
(use the silhouette, rebuild the topology) or `no` (unusable). A character that bends is never
`ready` without a passing bend test (`needs model bend`).

## Fake objects

A fake object is a parametric placeholder model, a `*.prim.ron` file (box, sphere,
cylinder, cone, capsule, plane, ramp, torus, with size, colors, pivot and segments). It
bakes to the same TMDL as a glTF on every target, so you can build a level before the art
exists. When the real model is ready, point the manifest entry's `file` at the `.glb`:
the handle stays the same, so every scene, material and code reference keeps working.
The editor creates them too (Create › Fake object, Shift+A).

## Blender

`tools/blender/` holds Python helpers for building assets inside Trino's limits:
vertex-color painting (`color_tools.py`), rigid rigs and clips (`rig_tools.py`), QA renders
(`qa_render.py`), automated repairs for outside models (`mesh_tools.py`: `clean(obj, weld=1e-4,
holes=8, scale=None, reduce_to=None)` returns what it did and the two-way BVH surface movement,
tested by `smoke_mesh.py`) and an exporter that checks the result with the engine's own bake
(`trino_export.py`). They work from Blender's console or through an AI agent driving
Blender.

```sh
cargo xtask blender smoke        # build a prop and a rigid character, export, run the gates
cargo xtask blender castle64     # rebuild castle64's Blender-authored models from code
cargo xtask blender lamplighter --sheet   # draw art/lamplighter/ and check that its views agree
cargo xtask blender old-street --layout   # rebuild the old street: its kit and ground, and with --layout its prefabs and scene (docs/OLD_STREET.md)
```

`blender smoke` skips cleanly when Blender is not installed; `blender castle64` fails.

A person starts from `body_tools.py` (the body), `rig_tools.py` (`humanoid`, `weights_by_rule`,
`weights_report`: one skeleton on three tiers) and `humanoid_clips.py` (walk, run, idle and wave for
any proportions). `cargo test -p xtask --test blender_rig -- --ignored` runs them through the engine.

**Model sheets** (`ref_tools.py`): a drawing with front, side, back and other views at one scale,
and the difference between it and the model in centimetres.

- `model_sheet("art/lamplighter/sheet.json")` cuts the views and puts each on a plane with its orthographic
  camera, feet at 0. The JSON beside the image holds the views (`rect_px`, `axis_px`, `ground_px`,
  `azimuth_deg`), `px_per_m`, and the landmarks (`point_m`, or marks in two `views` in the image's pixels;
  `loose: true` for what the drawing cheats on). A plain image takes `views=[..]` and `height_m`.
- `sheet_check(sheet)` names the view that disagrees, before anything is modeled on it.
- `compare(objs, sheet)` draws the model from the same cameras and answers with the overlap (IoU), the
  largest distance between the outlines and sentences such as `shoulders 3.1 cm too wide (front)`.
  `exclude=["hair", "coat"]` leaves parts out, by mask files (`masks`) or by the drawing's flat colors
  (`part_colors`, with `part_ink` for its lines). `overlay` puts both outlines in one picture.
- `elevation(image, height_m, yaw)` is one such view alone, for a building's front;
  `figure_m=1.8` stands a person beside it. The paper's color must not be used inside a drawing.

Only our own drawings, or images whose license allows it, enter the repository.

castle64's models
(`tools/blender/castle64_models.py`) are the reference for budgeted props: only the faces
a camera can see, so the CC0 KayKit doorway went from 1068 to 75 triangles.

## Art plans

Multi-part models built across sessions can track their parts, references, triangle
budgets, border contracts, quality gates and human approvals in `art/<name>/plan.ron`
(see [art/README.md](../art/README.md)). Plans live outside `assets/`, so they never
enter an asset bake or a release package. Blender's `tools/blender/art_tools.py`
(`part_dump`) writes canonical part dumps under `target/art/<name>/parts/<part>.part.json`
for fingerprinting, and `cargo xtask art status|check|review|approve|reopen` drives the
workflow (moving an approved part back to `Review` whenever a vertex changes).

## Materials, impostors, particles, scenes

- **Materials** (`assets/materials/*.material.ron`, logical path `materials/<name>`):
  tint, shading, emissive, double-sided, texture, filter, detail layer, gloss. Scenes and
  prefabs reference them; code uses the equivalent `ModelParams`. `emissive_strength: 4.0`
  (0 to 15.9) makes the emissive brighter than white, for bloom, and `metal: 200` (0 to 255)
  gives the highlights the surface's color and takes diffuse away: PC and Web, ignored on
  the consoles ([ADR 0065](adr/0065-emissive-strength-and-metal.md)). On every target:
  `uv_scroll: (0.0, 0.5)` moves the texture, in repeats per second on the clock of
  `Renderer::set_water`; `decal: true` marks what lies in the plane of another surface, so it
  covers it without z-fighting (on the N64 each one is a CPU draw: keep to 8 in view at 60 fps,
  16 at 30); `wrap: Clamp` stops the texture at its edges, and not together with `uv_scroll`: the picture
  would leave its quad and jump back
  ([ADR 0066](adr/0066-texture-scroll-decals-and-wrap.md)).
- **Stylized liquids** (`liquid: Some((mask: "sprites/cells", deep: (…), mid: (…), light: (…)))`
  in a material, [ADR 0073](adr/0073-stylized-liquids.md)): slime, lava, cartoon water, a fall. The
  mask's R, G and B are veins, body and streaks; the material sets how its four reads run and where
  their sum is cut. `painted: true` gives the mesh's vertex color fixed meanings: foam, turbulence,
  speed (128 = the material's), cut. PC and Web, with the light, fog, shadows and mirrors
  of any model; `glow` gives light off, `tear` frays the border that the vertex alpha
  draws (the end of a fall) and `waves` lift what lies flat (two, each with its direction,
  length, period and height), less where the paint is foam. The Inspector's material section
  has all of it. The consoles draw the liquid's mean color with the vertex
  color and the light, so give them a mesh with its own colors where the PC's is painted.
- **Stylized toon shading** (`ramp: (shade: "#b98a8f", at: 0.45, soft: 0.03, bias: Vertex)` and
  `outline: (color: "#2a1c20", px: 1.5, width: Vertex)` in a material,
  [ADR 0115](adr/0115-toon-ramp-and-hull-outline.md)): per-pixel two-band light (sun shadow and
  local lamps summed before the cut) and an inverted-hull outline pushed along welded smooth
  normals on PC and Web (`Caps::toon`). glTF custom attributes `_RAMP` (threshold bias, 0.5 =
  neutral) and `_LINE` (line width, 0 = none at eyes/mouth) bake into TMDL `TOON` on PC/Web;
  `outline_normals = true` in `[models.*]` stores angle-weighted welded smooth normals in `TOON`.
  Consoles omit `TOON` and draw plain shading, with an optional static baked hull via
  `outline_hull = { width_cm = 0.8, color = [r, g, b] }` in `[models.*]`.
- **Levels of detail** (`lods = { levels = 3, error = [0.004, 0.012, 0.04], lock = "borders" }` in
  `[models.*]`, [ADR 0132](adr/0132-levels-of-detail-made-by-the-bake.md)): the bake makes lighter
  meshes, each within an error in metres of the model, as `models/<x>.lod1` and on. A scene's `lod:
  Auto` draws each from where its error is a pixel. `model inspect` lists them with their
  error and their start per platform; the same bytes on every host.
- **Impostors:** the engine renders a model from N angles into an atlas (its own T&L and
  a CPU rasterizer, so the bytes are deterministic) for a far LOD level drawn as one
  billboard, under the textures baked into the model. `cargo xtask impostor new|bake|check|list`, or the editor's Model › Impostor.
  On the N64 an impostor can cost more than the RSP draw it replaces, so give the N64 its
  own distance.
- **Particle effects** (`*.particles.ron`): emitter settings with a cap per platform.
  `cargo xtask particles new|check|inspect`.
- **Quality presets** (`assets/quality.ron`, ADR 0023 §6): what Low, Medium, High and
  Ultra mean for the project on the PC and the Web, each preset naming only what it
  changes (`(version: 1, low: (render_scale: 0.6, frame_limit: "30"))`); `trino.toml`
  `[pc.quality] default = "auto"|"low"|…` picks the first launch. Every value is checked
  by the bake. `cargo xtask quality show|set|reset|check`, or the editor's Quality tab.
- **Scenes and prefabs** (`scenes/`, `prefabs/`): see the
  [scene-authoring](../.agents/skills/scene-authoring/SKILL.md) skill.
  `cargo xtask scene check` validates them, `scene export` writes one as Rust data,
  `scene budget` reports each console's frame cost.
- **An exact rotation** (scene v12, prefab v10, [ADR 0096](adr/0096-exact-rotation.md)): a
  transform may have `quat: (x, y, z, w)` after `rot`. It is then the rotation, kept bit for bit;
  `rot` stays as what people read. Turning the entity in the editor rewrites both. Without `quat`
  a file is what it was, its version too.
- **A project's own bake** reads a scene with `trino_scene::authored(&scene, &library)`: every
  entity, the hidden ones too, with its parent, its exact `transform` and its components, prefab
  instances already replaced by their parts. `f32`s in the files are exact both ways.
- **Game data** (`props`, scene v9, prefab v7, TSCN v11, [ADR 0053](adr/0053-scene-props.md)):
  an entity's `props: Some((kind: "warp", fields: [(key: "to", value: Entity("gameplay/exit")),
  (key: "lift", value: F32(0.25))]))`. The bake writes a props section after the physics
  section (the environment's last 8 bytes point to it) **only for a scene that has props**; the
  others stay the v9 blob. `scene export` writes the same bytes as `PROPS_BYTES` / `PROPS` (bounded to `NODES`; a scene with
  none still ends with an empty `PROPS`, so `scene::PROPS` exists for every scene and platform).
  Read with `BakedScene::props(node)`. The section is a header, 20-byte entries (node, kind),
  20-byte fields (key, tag, three words), the lists' words and a UTF-8 pool; `scene check`
  reports broken references, wrong types, an `Asset` the manifest does not declare and a key
  typed differently in two scenes.
- **Several blocks of props** (`blocks`, scene v13, prefab v11, TSCN v17,
  [ADR 0097](adr/0097-several-blocks.md)): `blocks: [(kind: "mover", fields: [..]), (kind: "trigger",
  enabled: false), (kind: "trigger", fields: [..])]` on an entity that has more than one; one block stays
  `props`. The order is kept, a kind may repeat and `enabled` is only a value the game reads. An instance
  changes one with `blocks: [(kind: "trigger", nth: 1, enabled: false, fields: [..])]` in its override
  (`nth` from 0). A scene with at most one block per node, all enabled, bakes as before.
- **Which tags there are** (`assets/tags.ron`, optional, [ADR 0104](adr/0104-tags-problems-autosave.md)):
  `(version: 1, tags: [(name: "player", help: "Who the camera follows"), (name: "hazard")])`. With the
  file, `scene check` refuses a tag that is not in it, in scenes and prefabs, and the Inspector offers
  its names in this order; without it a tag is any text. A project's own tool may write the file.
- **What props hold** (`assets/props.schema.ron`, optional,
  [ADR 0092](adr/0092-props-schema-and-instance-overrides.md)): `(version: 1, kinds: [(kind: "patrol",
  fields: [(key: "sight", default: F32(4.0), min: 0.5, max: 8.0, unit: "m", gizmo: Sphere)])])`. A
  field's type is its default's; `min`, `max`, `unit`, `help` and `gizmo` (`Sphere`, `Box`, `Point`,
  `Path`) are optional. A gizmo takes options ([ADR 0102](adr/0102-shape-tool.md)): `gizmo: Box(offset:
  "center", scaled: true, color: (255, 120, 60), arrow: true, label: "Pushes")`, where `offset` is the key of
  another `Vec3` field of the kind; in the editor the Shape tool (T) drags them all. A `Path` also takes
  `closed` and `smooth` ([ADR 0108](adr/0108-paths.md)), each `true`, `false` or the key of a `Bool` field of
  the kind: the editor draws and measures it with `trino_core::path`, which a game walks it with, and the
  Shape tool also adds a point (Shift + click or drag its line) and deletes one (Ctrl + click, or Delete
  over it). A point written twice is a corner in a smooth path. `scene check`, the bake and `scene export`
  then refuse an unknown kind or key, another type and a number out of range; the editor has a field and a
  gizmo for each. The file is
  not baked, and a default is never filled in. **It can be written by a tool** from the project's own code:
  its format is stable (`version` 1 only gains fields that may be left out), and `trino_scene::schema` says
  what a generator can rely on and has the types to build, check and write one.
- **More types of props** (scene v14, prefab v12, TSCN v18,
  [ADR 0098](adr/0098-more-types-of-props.md)): `Enum("walk")` and `Flags(["fire"])` choose from the
  field's `options` in the schema, `Struct([(key: .., value: ..)])` and the list `Structs([[..], [..]])`
  have its `fields`, `Block((entity: "gate", nth: 1))` points at a block of the kind `block`, and
  `Curve((keys: [(time: 0.0, value: 1.0), (time: 1.0, value: 0.0)]))` is a curve file's body; `Enums` and
  `Blocks` are lists. Names are baked as the option's position or bit, so **a new option goes at the end**,
  or the scenes are baked again. A scene that uses none bakes as before.
- **Materials per submesh** (`materials` on an entity's `model`, scene v9 and prefab v7
  unchanged, TSCN v12, [ADR 0059](adr/0059-tmdl-submeshes.md)): `model: Some((path:
  "models/house", materials: ["materials/wall", "materials/roof"]))`. Entry `i` is the material
  file of submesh `i` (see Models); `""` keeps the entity's `material`, and the entity's `tint`
  multiplies each. At most 8; an unknown material is a warning. In the editor the Inspector has a
  slot for each, and a material dragged from Assets goes on the submesh under the pointer (Alt: the
  whole model). A scene where some node has
  them bakes **TSCN v12**: v11's environment plus 8 bytes (the surfaces section's offset and
  length; a v12 blob always has the props pointer, 0 when it has no props), and a section
  `u32 count`, `count` ascending node indices, `count` 164-byte blocks (a count byte, three
  reserved, up to 8 surface records of 20 bytes: flags, gloss, filter, detail scale, tint,
  emissive, texture, detail sprite). Other scenes stay the v9, v10 or v11 blob they were, byte
  for byte. `scene export` writes the same block as `surfaces: Some(&node_surfaces(&[..]))` on
  the node (`None` for the rest). Read with `SceneNode::submesh_surfaces()`;
  `draw_nodes` draws one batch per surface. `BakedScene::validate_surfaces` checks a section
  (`parse` does not look at it, like props).
- **Emissive strength and metal** (`emissive_strength`, `metal` in a material, TSCN v13,
  [ADR 0065](adr/0065-emissive-strength-and-metal.md)): a scene where some draw has either bakes
  **TSCN v13**, v12's layout, so an engine from before them refuses it instead of misreading a
  surface. Other scenes keep their version and bytes. A decal, a clamped or a scrolling texture on
  some draw ([ADR 0066](adr/0066-texture-scroll-decals-and-wrap.md)) makes it **v14** for the same
  reason.
- **Lights** (scene v10, prefab v8, TSCN v16, [ADR 0088](adr/0088-scene-lights.md)): `light:
  Some((kind: Spot(inner: 20.0, outer: 30.0), color: (255, 230, 190), intensity: 1.5, radius: 8.0,
  shadow: Some((strength: 0.8))))` on an entity. Every field has a default (`Some(())` is a white point
  light that reaches 6 m); the angles are half-angles in degrees and a spot shines along the entity's
  +Z. A scene with a light bakes **TSCN v16**: 8 bytes at the end of v12's environment (the lights
  section's offset and length in the data table), and the section, `u32 count` then 40 bytes a light,
  ascending by node (`trino_core::scene_light::SCENE_LIGHT_BYTES` lists them). Exported code has the
  same table as `LIGHTS`. Worked example: `scenes/lanterns.scene.ron`.
- **Levels in several files** (scene v17, [ADR 0105](adr/0105-levels-in-several-files.md)): `parts:
  ["valley/north", "valley/river"]` lists scene files in the level's folder or below it. Declare the level in
  the manifest: it bakes with all of them, to the bytes one file would give. A console that loads a level in
  pieces declares each piece as a scene of its own, and not the level: `assets check` then holds each piece to
  the RAM budget, and the level to none. It names in a note each part of such a level that is not declared: no
  budget is held to it.
- **Prefab variants** (prefab v14, [ADR 0103](adr/0103-prefab-changes-and-variants.md)): a prefab
  file with a `base` (an instance: a path and its overrides) in the place of its `root`. It follows the base.
- **Effects and cameras** (scene v15, prefab v13, TSCN v19,
  [ADR 0107](adr/0107-effects-and-cameras-on-entities.md)): `particles: Some((effect:
  "particles/campfire", playing: false))` and `camera: Some((fov: 60.0, near: 0.05, far: Some(40.0)))` on
  an entity; `playing` is `true`, and the camera's fields are the engine's own with no `far`, when left
  out. A scene with either bakes **TSCN v19**: 16 bytes more at the end of v16's environment (the
  offset and length of each section), then `u32 count` and 12 bytes an effect
  (`trino_core::scene_table::SCENE_EFFECT_BYTES`) or 16 a camera, ascending by node. Exported code has
  them as `EFFECTS` and `CAMERAS`. Worked example: `scenes/camp.scene.ron`.
- **Collision** (TSCN v7, [ADR 0035](adr/0035-physics-2.md)):
  - **Colliders.** An entity's `collider: Some((shape: Box(size: (1, 1, 1)), offset: (0,
    0.5, 0), trigger: false, layer: "world", one_way: false))`.
    - Shapes: `Auto`, `Box`, `Sphere`, `Capsule`, `Ramp(size: (2, 1, 3), dir: PosZ)` (the
      top rises toward `dir`) and `Mesh("models/x")`.
    - `layer` is written bare and names a layer of `assets/physics.ron`; without it the
      collider is on the default layer.
    - `one_way` is for boxes only.
  - **Character.** `character: Some((height: 1.7, radius: 0.3, max_slope_deg: 45.0,
    step_height: 0.3))` is a player's or an NPC's body for the engine's controller, its
    origin at the feet.
  - **Layers.** `assets/physics.ron` is `(version: 1, layers: ["world", "player", ...],
    ignore: [("enemy", "pickup")])`. It bakes `physics/layers`, and `cargo xtask physics
    layers` edits it.
  - **Checking.** `cargo xtask physics check|query` validate and query a scene.
  - **Example.** `scenes/physics_playground.scene.ron` is the worked example.
- **Shadows** (scene v7, prefab v5, TSCN v5, [ADR 0025](adr/0025-shadows-per-tier.md)):
  `environment.shadows: Some((tier_max: Map, distance: 40.0, softness: 160, color: (0, 0,
  0, 140), map_size: 0))` (every field defaults, `enabled: false` keeps the tuning) and an
  entity's `shadow: Some((cast: Auto, radius: 0.5, receive: false))`. `cast` is `None`,
  `Blob`, `Mesh` or `Auto` (the shape where the tier draws shapes, a blob on the N64);
  `receive: true` makes the top of the entity's collider, or else its model's bounds, a
  surface blob and planar shadows land on. Older files load with no shadows. The bake
  writes them into the TSCN (`BakedScene::shadows`, `receivers`), and `scene export` into
  `SHADOWS` and `RECEIVERS`; a game hands both to the renderer each frame.
  `unshadowed: true` keeps the sun's shadow off the model under the linear-light tier.
- **Linear light** ([ADR 0067](adr/0067-linear-light-tier.md)), the PC's and the Web's:
  - **The block:** `environment.linear_light: Some((sun: 1.6, ambient: Trilight(sky: (200,
    210, 255), equator: (120, 120, 120), ground: (60, 45, 30), intensity: 1.0), falloff:
    InverseSquare, diffuse: 0.96, shadow_strength: 0.8))`. Every field defaults
    (`linear_light: Some(())` lights with `environment.light`) and `enabled: false` keeps
    the tuning. A file without the block draws what it always drew. The emissive of a
    material shows through its texture, as without the block.
  - **Fields:** `sun` multiplies `light.color` in linear light (missing: `1 − light.ambient`);
    `ambient` is `Light` (the light's own), `Trilight` or `Sh([(r, g, b); 9])`, linear and
    already convolved with the cosine lobe, in `AmbientSh::basis`'s order; `falloff` is
    `Smooth` or `InverseSquare`.
  - **Reflection** ([ADR 0069](adr/0069-linear-environment-reflection.md)): `reflection: 1.0`
    makes surfaces mirror their surroundings by their material's `gloss` and `metal` (0, the
    default: off). `surroundings` is `Ambient` (the ambient's colors, the default) or
    `Gradient(sky: (120, 170, 255), horizon: (230, 235, 240), ground: (70, 60, 50),
    intensity: 1.0)`.
  - **To match a picture made elsewhere** ([ADR 0083](adr/0083-measured-rim-and-metal-highlights.md)),
    both 0 (off) by default: `grazing: 1.0` mirrors more on faces seen edge-on (it needs
    `reflection`), and `metal_shine: 1.0` gives metals the highlights of the glTF model (GGX,
    in the metal's color and strength) under the sun and the lamps, a matte metal's wide one
    too.
  - **Code and bakes:** `scene export` writes `LINEAR_LIGHT` for
    `Renderer::set_linear_light`; TSCN carries none, like `ao` and `post`.
- **Linear blending** ([ADR 0068](adr/0068-linear-blending.md)), the PC's and the Web's:
  `environment.linear_blend: Some((scene: true, ui: true, text: true))` mixes the translucent
  3D, the 2D and the text in linear light, each on its own (a class left out is off). It needs
  no `linear_light`. With `post`, `scene: true` also covers 2D drawn before the last 3D in view
  (draw a steady HUD after the 3D, or turn the three on together), and antialiased edges average light. `scene export` writes `LINEAR_BLEND` for `Renderer::set_linear_blend`;
  TSCN carries none.
- **Stereo 3D** ([ADR 0032](adr/0032-stereoscopic-3d.md)):
  - **The block:** `environment.stereo: Some((enabled: true, max_separation: 0.06,
    convergence: 4.0, policy: Auto, budget_us: 16667))`. Every field defaults, and
    `stereo: Some(())` is a valid start.
  - **Where it applies:** the 3DS top screen draws one picture per eye while its slider
    is up. Every other target ignores the block.
  - **Code and bakes:** `scene export` writes `STEREO`, which the game passes to
    `Renderer::set_stereo` right after `begin_frame`. TSCN carries none.
  - **Cost:** `scene budget --stereo` prints the cost per eye.

- **Post-processing** ([ADR 0033](adr/0033-post-processing-stack.md)):
  - **The block:** `environment.post: Some((exposure: 1.0, tonemap: AgX, bloom:
    Some((threshold: 0.8, intensity: 0.6, radius: 0.6)), grading: Some("luts/dusk"),
    vignette: 0.2, grain: 0.0))`. `tonemap` is `None`, `Reinhard`, `Aces`, `AgX` or
    `Neutral` (Khronos PBR Neutral). Every field defaults (`post: Some(())` is the
    neutral stack) and `enabled: false` keeps the tuning.
  - **Code and bakes:** `scene export` writes `POST` for `Renderer::set_post`; TSCN
    carries none. `scene export --platform n64 --bake-grading` grades the scene's
    colors; `bake_grading = true` on `[scenes.*]` does it for the consoles' TSCN.
  - **Glow:** an entity's `glow: Some((radius: 0.5, color: (255, 255, 255, 255),
    sprite: None, mode: Baked))` draws a halo of `sprites/glow` where the target has
    no bloom (`Always`: everywhere); TSCN v6 and codegen carry it.
  - **Before/after:** `cargo xtask scene shot <scene.ron> --platform pc|n64|3ds|web
    --post game|on|off|bloom`; `cargo xtask post check` validates the references.

## Environment art: new files, fields and versions

Scenes are at version 18 and prefabs at 15. As before, a file is written with the lowest version
that holds it. `PRODUCTS_VERSION` is 8 (`trino_asset_pipeline::products`): it is part of the key
of what the bake makes from a scene (clusters, proxies, decals, painted copies, plants), and goes
up when any of those would come out different for the same input.

Files (the skill has the fields, the ADR the reasons):

| File | What it is | See |
|---|---|---|
| `assets/surfaces/<name>.palette.ron`, `[palettes.<name>]` | up to 16 surfaces a vertex picks from (`SURF`); blob `TPAL` | [ADR 0123](adr/0123-surface-palettes.md), [add-asset](../.agents/skills/add-asset/SKILL.md) |
| `assets/trims/<layout>.trim.ron` | the strips of a trim sheet, read by the tools; the sheets are sprites | [ADR 0125](adr/0125-trim-sheets.md), [environment-art](../.agents/skills/environment-art/SKILL.md) |
| `kits/<name>.kit.ron` | parts of a modular kit over prefabs; an entity's `kit`, `run` and `loosen` | [ADR 0126](adr/0126-modular-kits.md), [scene-authoring](../.agents/skills/scene-authoring/SKILL.md) |
| `assets/foliage/<name>.foliage.ron` | what grows, and how densely; an entity's `foliage` and the scene's `environment.wind`. PC and Web: blob `TFOL`; consoles: merged meshes | [ADR 0130](adr/0130-foliage.md), [environment-art](../.agents/skills/environment-art/SKILL.md) |
| `paint/<scene>/<entity>.tpnt` | masks painted on one instance (`paint`, `auto_masks`). PC and Web: blob `TPNM`; consoles: a copy of the model | [ADR 0128](adr/0128-painted-masks-per-instance.md), [scene-authoring](../.agents/skills/scene-authoring/SKILL.md) |
| `stories/<name>.story.ron` | panels with a camera, captions and voices; blob `TSTO` | [ADR 0136](adr/0136-story-scenes.md), [ui-authoring](../.agents/skills/ui-authoring/SKILL.md) |

Fields:

- `[art]` in the manifest: `texel_density = { pc, web, n3ds, n64 }` (pixels per metre) and
  `max_texture`; a `[models.*]` entry may set its own `texel_density`
  ([ADR 0120](adr/0120-texel-density.md)).
- `static: true` (it never moves; inherited), `merge` and `proxy`: the bake joins static pieces
  and makes the far stand-in of a building ([ADR 0134](adr/0134-static-merging-and-proxies.md)).
- A cell's `exterior` and `environment`, and a portal's `open`, `preload`, `limit` and `stand_in`:
  a house with rooms and doors ([ADR 0133](adr/0133-house-interiors.md)).
- `lod: Auto`: the levels the bake made, each from where its error is a pixel
  ([ADR 0132](adr/0132-levels-of-detail-made-by-the-bake.md)).
- `environment.shadows.cascades` and `cascade_split`: the sun's map in 1 to 4 (0: the quality preset's), PC and Web
  ([ADR 0135](adr/0135-sun-shadow-cascades.md)).
- `decal: Some((material, size, ..))`: a mark projected on the static surfaces behind it, cut into
  a mesh by the bake ([ADR 0129](adr/0129-projected-decals.md)). It is not a material's
  `decal: true` (above).

A baked scene takes the highest version it needs:

| TSCN | What it adds |
|---|---|
| v22 | a directory of tagged chunks; doors and what a room changes of the environment |
| v23 | the table of surface sets: a material's maps |
| v24 | a set with a palette, a fourth or projected layer, or a waterline |
| v25 | painted instances (`PNTM`) |
| v26 | plants (`FOLI`) |
| v27 | levels of detail of `lod: Auto` |
| v28 | sun shadow cascades (`CASC`) |
| v29 | the scene's wind |

## Grading LUTs

`[luts.<name>]` (issue #64): `file = "luts/dusk.png"` is a strip PNG `n²×n` — `n`
slices of blue side by side, red along x inside a slice, green down y, 2..=64 texels
per axis — or an Adobe/Resolve `.cube`. `cargo xtask lut neutral [--size 32]` writes
the identity to edit in any image tool, `cargo xtask lut inspect <file|luts/x>` says
how far one moves colors.

- **PC and Web:** baked to a `TLUT` blob (logical `luts/<name>`, the blob and
  `LutId` share the hash); hosts upload it to the renderer; `PostSettings::grading`
  names it.
- **Consoles:** no LUT at run time. `grading = "luts/<name>"` on a `[models.*]` entry
  grades its vertex colors in the N64 and 3DS bakes (on a `[sprites.*]` entry, its
  pixels); the PC bake keeps the model as authored and adds a graded twin that the
  PC's console profiles draw. Unlit colors match the PC's run-time grading exactly;
  lit ones differ by the order (graded before the light).

## Tuning tables

`[tuning.<name>]` (issue #184, [ADR 0087](adr/0087-tuning-tables.md)) is a game's balance as text: a
RON file that declares its types and the tables that use them, written as Rust constants. This is the
platformer's:

```ron
(
    version: 1,
    types: (
        Walker: (speed: F32, jump: F32),
        Pickup: (reach: F32),
    ),
    tables: (
        hero: Walker(speed: 100, jump: 250),
        coin: Pickup(reach: 5),
        flag: Pickup(reach: 7),
    ),
)
```

```toml
[tuning.platformer]
file = "tuning/platformer.tuning.ron"           # under assets/shared/
rust = "examples/platformer/src/tuning_gen.rs"  # from the project's root, committed
live = true                                     # the PC follows the file while the game runs
```

- **Fields** are `Bool`, `I32`, `F32`, `Text`, `Vec2`, `Vec3`, `Color` (three or four bytes), a type of
  the file, or `List(<field>, <count>)`, an array. Every field is there in every table.
- **In the game:** `pub mod tuning { include!("tuning_gen.rs"); }`, then `Platformer::BAKED.hero.speed`
  (a constant), or a `Live<Platformer>` in the state for the PC to change. The
  [cookbook](COOKBOOK.md#tune-the-balance-of-a-running-game) has the code.
- **Commands:** `cargo xtask tuning check` names each unknown field, missing field and wrong type as
  `file:line:column`; `tuning export` writes the Rust (`build`, `run` and `watch` do it first); `tuning
  diff <rev> [<rev>]` prints what changed as a Markdown table for a pull request.
- **A stale file doesn't compile:** after an edit, a plain `cargo build` stops with the RON file and
  the line until the export runs. Comments and spacing may change freely.
- **Targets:** the N64, the 3DS and the Web have the constants and no blob. The PC bakes a `TTUN` blob
  for a `live` table; one written for other fields is refused with a `TRINO_TUNING:` line, and the
  game keeps its values.
- **No per-platform override:** a file of the table's name under `assets/<platform>/` is an error.

## UI screens

A screen is a RON file in the project's `ui/` folder (ADR 0024); the bake turns it into the
`ui/<name>` blob on every target and checks its structure (a duplicate id or a navigation
target that does not exist fails the bake). Every new project starts with `title`, `pause`,
`options` and `controls`.

```ron
(
    version: 1,
    name: "pause",
    on_back: "resume",                 // what B / Escape sends
    theme: (font: "fonts/trino5x7"),   // and colors: panel, button, focus, focus_text...
    root: (
        children: [
            (kind: Rect(), anchor: Fill, bleed: true, color: Some((0, 0, 0, 160))),
            (
                kind: Stack(gap: 6),
                anchor: Center,
                children: [
                    (kind: Text, key: "pause.title", text: "Paused"),
                    (kind: Button, id: "resume", key: "pause.resume", text: "Resume", on_click: "resume", size: (Px(120), Px(18))),
                    (kind: Toggle, id: "music", text: "Music", bind: "music"),
                    (kind: Slider(min: 0, max: 10), id: "volume", text: "Volume", bind: "volume"),
                    (kind: Text, text: "Press START", visible_on: [N64, N3ds]),
                    (kind: Button, id: "map", text: "Map", on_click: "map", screen: Bottom),
                ],
            ),
        ],
    ),
)
```

- **Kinds:** containers `Overlay`, `Stack()`, `Grid()`, `Scroll()`, `List()`; leaves `Text`,
  `Image(sprite: "sprites/x")`, `Rect()`, `Button`, `Toggle`, `Slider()`, `Model3d(model:
  "models/x")`. A kind with settings needs its parentheses even without any (`Stack()`).
- **Layout:** `size: (Fit | Px(n) | Percent(n) | Fill, ...)`, `anchor` (nine points or
  `Fill`), `offset`, `padding`, `min`/`max`, in virtual units against `reference` (320×240
  by default; whole-pixel scaling). `bleed: true` ignores the safe area; `screen: Bottom`
  is the 3DS touch screen (the main screen elsewhere); `visible_on: [N64, N3ds, Pc, Web]`.
- **Stereo depth:** `depth: 6` floats a node and its children 6 px of parallax out of
  the 3DS top screen at the full 3D slider; negative values sink it. It is TUIL v3, and
  `ui shot --platform 3ds --stereo anaglyph` shows it.
- **Data:** `text` (`{}` takes the bound value), `key` (a string table entry, `text` is
  the default), `bind` (a value the game sets: `ui.set("volume", 7)`), `visible_if` and
  `enabled_if` (a bound value), `overflow: Visible | Clip | Ellipsis | Wrap`, `nav: (down:
  "id")` overrides, `preview: {"volume": Int(7)}` for the tools.
- **String tables:** `assets/i18n/en-US.ron` is `Strings(lang: "en-US", fallback: "",
  entries: {"pause.title": "Paused"})`; `i18n/<lang>` blobs, read with `StringsBlob` or a
  `Localizer` (plurals, formats, per-language fonts: [Localization](#localization)).

The game keeps a `ScreenBlob::new("pause")`, fetches it in `update_with` (it re-parses after
a live edit), and drives a `Ui<N>` with it; a game without blobs (tests, a server) uses
`cargo xtask ui export ui/pause.ui.ron src/ui/pause_gen.rs` and `include!`s the file.

```sh
cargo xtask ui check [screen..] [--platform n64] [--lang pt-BR] [--json]   # every target × language
cargo xtask ui shot pause --platform 3ds --lang pt-BR --focus quit --out pause.png
cargo xtask ui export pause src/ui/pause_gen.rs
cargo xtask ui list --json
```

`ui check` fails on any issue: a control the pad cannot reach (an error on the N64 and the
3DS), two controls whose boxes overlap, a screen over `Caps::max_ui_nodes` or
`max_ui_draws`, a text that overflows its box in any language, a glyph the font lacks, a
font, sprite or model not in the manifest, a key in no table. The editor's
UI tab edits the same file and shows the focus order, the overflows and each target.

## Accessibility data (ADR 0027)

Three sources bake into one generated blob, `access/data`, on every target (no manifest
entry; `AccessData` / `AccessBlob` read it):

- `assets/palettes.ron`: semantic colors with an alternative per color-vision mode
  (`protanopia`, `deuteranopia`, `tritanopia`, `grayscale`; a mode left out keeps the
  `base`), `distinct` groups that must look apart in every mode (`min_delta_e`, default
  20 CIE76 ΔE) and `contrast` pairs (`min`, default 4.5:1). A group a mode can't tell apart
  fails the bake.
- The manifest: `caption`, `important`, `caption_priority`, `direction` and
  `caption_seconds` on a `[sounds.*]` or `[music.*]` entry; `cvd_icon = "sprites/x"` on a
  `[sprites.*]` entry (the sprite a color-vision mode shows with it).
- `ui/themes/high_contrast.ron`: the UI's high-contrast theme (a screen `theme`; what it
  leaves out is the engine's `Theme::HIGH_CONTRAST`).

A UI node takes `cvd_icon: "sprites/x"` too (TUIL version 2). Caption keys live in the
same `assets/i18n/<lang>.ron` tables as the screens' keys. `cargo xtask access check`
validates all of it and lays every screen out at 200 % text;
[ACCESSIBILITY.md](ACCESSIBILITY.md) shows the game side.
## Achievements (ADR 0029)

`assets/achievements.ron` (achievements, stats, rich-presence keys; the editor's Project
› Achievements page) bakes to the `services/achievements` blob (`TACH`) on every target,
with no manifest entry, beside the UI blobs. An achievement's bit in a save is its place
in the file, frozen by `assets/achievements.lock` (`cargo xtask services lock`). Names and
descriptions are string keys; icons are sprites. `cargo xtask services check` validates,
`services export steam` writes Steamworks' files. See [SHIPPING.md](SHIPPING.md).

## Localization

One file per language, `assets/i18n/<lang>.ron`, named after its `lang` ([ADR
0026](adr/0026-localization.md), issue #59; the `localization` skill has the loop):

```ron
Strings(
    lang: "pt-BR",
    fallback: "en-US",                 // keys this table lacks come from en-US
    name: "Português (Brasil)",        // for a language menu (Localizer / StringTable::name)
    locale: (currency: "R$"),          // optional: overrides of the tag's defaults, written bare
    entries: {
        "menu.play": "Jogar",
        "guests.count": Plural(one: "{n} convidado", other: "{n} convidados"),
        "money": Format("{amount:currency}"),
    },
)
```

- **Entries:** text, `Plural(zero:, one:, two:, few:, many:, other:)` (the forms the
  language's CLDR rule uses; `plural: "Slavic"` overrides the rule) or `Format("…")`.
  Placeholders `{n}`, `{n:int}`, `{y:raw}`, `{x:num}`, `{amount:currency}`, `{d:date}`,
  `{s:str}`; `{{` and `}}` are braces. Number, money and date formats come from the
  language's `Locale` (`R$ 1.200,00`, `$1,200.00`, `1200,00 €`; dates `31/12/2026`,
  `12/31/2026`, `2026/12/31`).
- **Bake:** every shipped language → `i18n/<lang>` (`TSTR` v2: the locale, plural entries,
  the fonts it draws with) and `i18n/languages` (the tags, the default first), on every
  target, no manifest entry. A `qps-*` pseudo-locale bakes on the PC and the Web only.
- **Manifest:**

  ```toml
  [i18n]
  default = "en-US"
  languages = ["en-US", "pt-BR"]   # shipped (default: every table but pseudo-locales)
  extra_chars = "0123456789"       # every auto font also bakes these
  groups = true                    # per-language atlases in group i18n-<lang>
  check_fonts = ["fonts/ui"]       # what `i18n check` holds to each language
  blobs = false                    # the game keeps its tables in code (i18n export --rust)

  [i18n.overrides.ja-JP]
  "fonts/ui" = { pc = "fonts/ui-ja", web = "fonts/ui-ja" }

  [fonts.ui]
  file = "fonts/Roboto.ttf"
  size = 11
  chars = "auto"                   # exactly the glyphs the languages and the screens use
  extra_chars = "#*"
  per_language = true              # fonts/ui (the default's) + fonts/ui@pt-BR, ...
  ```

  `chars = "auto"` (TTF/OTF) bakes the shipped languages' glyphs, the UI screens' literal
  texts, the extras, the space and `?`. A glyph nothing uses is not baked.
  `per_language` gives each language its own atlas, smaller and N64-TMEM friendly; its
  `TSTR` maps the font to it and the UI swaps it with no game code.
- **Runtime:** `Localizer::load(platform)` reads every language; `pick(saved,
  platform.system_language())`; `tr(StrKey::new("menu.play"))`, `tr_fmt(key, &[Arg::money
  ("amount", 120_000)], &mut TextBuf)`, `plural`, `font`, `group`; the UI takes a
  `Localizer` as its `UiStrings`.

```sh
cargo xtask i18n check [--platform n64] [--strict] [--dir examples/x] [--json]
cargo xtask i18n pseudo [--from en-US] [--expand 40]      # assets/i18n/qps-ploc.ron
cargo xtask i18n export --csv strings.csv                  # import --csv to read it back
cargo xtask i18n export --rust src/strings_gen.rs          # static StringTable code
cargo xtask i18n stats | fonts [--platform n64] | list [--json]
```

`i18n check` fails on missing keys no fallback covers, placeholders that differ from the
default language's, glyphs a font lacks for a language on a target, and UI text that
overflows in a language on a target. It warns on plural forms a rule needs, keys only one
language has and atlases past the N64's TMEM, and notes keys nothing uses. The editor's
**Localization** tab edits the same files.

## Where an asset came from

An asset made outside the project says so in the manifest, whatever its kind:

```toml
[assets]
licenses = ["CC0-1.0", "CC-BY-4.0"]     # what this project accepts (SPDX names)

[models.lantern.origin]
kind = "downloaded"                     # original | generated | downloaded
author = "Kay Lousberg"
source = "https://www.kaylousberg.com"
license = "CC0-1.0"

[sprites.banner.origin]
kind = "generated"
tool = "PaintGen 2"
date = "2026-12-30"
plan = "paid"                           # the terms follow the tool and the plan of that day
prompt = "a red banner"
source = "https://example.com/jobs/1"
license = "CC-BY-4.0"
inputs = ["sketch.png, drawn by Ana", { file = "ref.png", origin = "a photo of ours" }]
```

- **Only tools read it.** An edit of `origin` or `licenses` changes no baked byte and bakes
  nothing again. A key that isn't one of these is an error that names the asset.
- **`cargo xtask assets check`** fails, with the asset's name, when a downloaded or generated
  asset has no `license` or no `source`, or a license off the project's list. Without
  `[assets] licenses` a default list applies (CC0, CC-BY, MIT, Apache-2.0, OFL, Zlib, 0BSD,
  Unlicense) and being off it only warns.
- It **warns** about an asset with no `origin` whose own file names someone: a glTF's
  `copyright`, `extras`, or a `generator` that is neither Blender's exporter nor Trino's; a
  font's, PNG's, WAV's or Ogg's author tags; a license file beside it. The message says which.
  A file that says nothing about itself is not found: write the origin when it comes in.
- **`cargo xtask assets credits [--out CREDITS.md] [--json]`** lists each outside asset once, by
  author, source and license. `package pc` puts the same file beside the game when there is
  any (`docs/SHIPPING.md`).
- It records what was said on the day. It is not legal advice.

What this repository ships from outside and is in no manifest keeps its license beside it:
KayKit's original doorway (`assets/shared/models/castle64/door_kaykit.LICENSE.txt`, a test
fixture), the editor's Inter and JetBrains Mono (`crates/editor/assets/fonts/*-OFL.txt`) and the
Basis Universal transcoder (`apps/web/vendor/basis/README.md`).

## Checking your work

1. `cargo xtask assets pc` (and a console build when the toolchains are installed): format
   and size problems are bake errors.
2. `cargo xtask scene check` when scenes or prefabs reference the asset.
3. `cargo xtask model inspect <file>` for models, `cargo xtask texture inspect
   sprites/x` for textures, `cargo xtask audio inspect music/x` for sounds,
   `cargo xtask impostor check` for impostors, `cargo xtask quality check` for the
   presets.
4. `cargo xtask assets check` (and `assets report`) when groups, scenes or an `origin` changed.
5. `cargo xtask ui check` when screens or string tables changed.
6. `cargo xtask access check` when palettes, captions, the high-contrast theme or screens
   changed (every screen at 200 % text).
7. `cargo xtask test`.
