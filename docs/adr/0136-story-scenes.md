# ADR 0136: Illustrated story scenes as data

Status: accepted (January 2027, GitHub #380).

## Context

A game tells its story between levels with painted panels: a few layers, a slow camera, a
caption, a voice. Trino had nothing for it. A game wrote the timeline by hand, once per
target, with its own skip, pause, subtitles and loading screen. Not asked: video files and
a 3D cutscene timeline.

## Decisions

### 1. The same pipeline as UI screens (ADR 0024)

`stories/<name>.story.ron` → `trino_scene::story` (parse, validate, encode) → the
`stories/<name>` blob (`TSTO`) on every target, with no manifest entry →
`trino_core::story::{StoryBlob, Story, StoryPlayer}` (`no_std`, no allocation). The bake
rides `ui::bake_through`, so the PC and Web packs and the N64 and 3DS images already carry
it. The player draws with `fill_rect`, `draw_sprite` and `draw_text` only, so no backend
changed.

A panel has at most 4 layers, 8 camera keys and 8 voices; a story at most 32 panels. The
camera is `(x, y, zoom)` keys, eased or linear. A layer covers the screen, and its
`depth` (1 far, 0 near) scales how much the camera moves it.

### 2. Time is `dt` alone

The player advances by the game's `dt`, so a recording replays it and every target runs
the same timeline. A voiced panel lasts as long as its longest voice across languages plus
0.6 s, measured from the WAV master at bake time. The issue allowed reading the audio
clock for the wait; baking the length is stronger, since nothing machine-dependent reaches
the timeline at all.

A load is the one thing that depends on the machine. A panel waits for its asset group and
a story started with `start(Some(group))` ends when both the panels and that group are
done, showing a progress bar. `state_hash` maps loading onto playing and waiting onto done
and holds the panel, its time, the skip, the pause and the skipped flag. A game that
records must hash only frames whose panel time moved, or accept that load frames differ.

A level may need more than its group: `StoryPlayer::set_hold(true)` keeps the story from
ending. A PC or Web game holds its recap until the level's pipelines are built: at the
load's start it asks `Renderer::precompile` for what the level draws with (`with_linear`,
`with_precision`, `with_surfaces`; plain `EVERYTHING` leaves those to the first frame),
and says `set_hold(!renderer.precompile_status().is_done())` before each update. The
engine's scene player asks when it opens a scene (`ScenePlayer::warm_up`).

The player holds the current panel's group and the next one's, and lets go of the others.
A group is held by each who asked for it (`trino_core::GroupHolder`: the game's
`load_group`, `CellGroups`, a story) and is freed when the last lets go, whichever asked
first: a story never frees a level or a door's room, and a cell leaving never takes a
panel off the screen. A skip shows no further panel, so the story lets go at once of a
panel group still on its way: held by nobody else, its load stops.

A story covers a load, so its own groups must not queue behind it. The panels' groups are
asked with `Platform::load_group_for(.., GroupHolder::Story)` (`unload_group_for` lets go;
both are default methods, no `GAME_API_VERSION` bump). `trino_core::group::GroupTable`
serves those before the others, and each host's loader
sets the bundle it was reading aside, keeps its position and what it installed, and takes
it up afterwards. Nothing is read twice. On the Web the load is set aside once the other's
bytes have arrived; while they are on the way it goes on, and a load whose bytes are here
begins. A download that fails fails its own group only. A panel group the story lets go of
before it arrived, and that nobody else holds, is aborted.

The limit: a recording stores buttons by frame and no loads. A skip or an A pressed while
something loads can land on another step on a slower machine. `TREC` was not changed for
it.

### 3. Buttons and the player's settings

A (or a click or tap) ends a panel after 0.3 s. Start pauses. Holding B for 0.8 s skips a
`skippable` story; with hold-to-toggle on, one press starts the skip and another stops it.
A change of language restarts the panel's voice, and seeks it to where the panel is on the
backends that can (`set_voice_position`). The N64 and the 3DS cannot seek, and the N64
cannot pause a bus either: there the voice starts again from its beginning, after a
language change or a pause, while the panel's time goes on. The timeline stays the same on
every target; the picture and the voice may end apart by what had already played.

A caption whose voice speaks the player's language is a subtitle and follows
`AccessSettings::captions`. A silent panel's text, and one whose voice speaks another
language, always shows. The story says what its default voices speak (`voice_language`,
else the project's default language), baked into the blob's header. With `reduce_motion` the camera
stays at its first key and a panel whose camera would move fades in over at least 0.4 s.

### 4. Tiers

- **PC and Web:** layers of any size, up to four.
- **3DS:** 400×240 layers at stereo depths (`set_layer_depth`, from each layer's `depth`);
  the caption on the touch screen.
- **N64:** two layers a panel: the N64 bake and `story check` refuse more (a PC-only game keeps
  its four). A story gives the console its own merged background with `visible_on`. Layers are CI4 or CI8; the player draws each in
  strips that fit texture memory (the rule PC strict mode holds a draw to), and they come
  from the panel's group between panels.

### 5. `cargo xtask story`

`check` fails on a missing image, voice, music, font or string (naming the panel and
language), on an asset outside the panel's group, on two stories of one name, on a name
over 56 bytes (`StoryBlob::new`'s), and on a caption past 40 % of its screen at 200 % text; it warns when the camera shows past a layer's edge, and reports each
panel's texture memory on each console. `shot` renders a contact sheet per target, `play` opens
a window, and `play --headless` prints the timeline and its hash. The editor's Story tab
(opened on demand) shows the panels, a time bar and the picture per platform. A panel that
waits for A has no length of its own: `shot` and the tab show it for five seconds, or
longer than its camera and twice its fade, so the preview is not the black of its fade.

## Consequences

- A story with a very long voice costs that audio in the panel's group.
- Timing is fixed by the bake: replacing a voice needs a rebake to change the panel's
  length.
- The player's code is linked only by games that use it, and by the engine's self-test.
  The N64 self-test ROM links it only with `TRINO_N64_STORY=1`: its ~20 KB of code is more
  than the base console has to spare, and CI's default ROM does not run the step.

## Measured

**Base N64** (CI, ares without the Expansion Pak, against the build without story
scenes, commit `1c32289b`). `.text` is 320 bytes larger, `.rodata` 16, `heap_total`
336 bytes smaller, and the heap's slack over the whole self-test is 73 728 bytes on both
(the gate is 32 768). The story step is opt-in and needs the Pak: its ROM's `.text` is
30 KB larger than the default one.

**The recap over a real level** (the old street of #361 as it was then, whole: it had no
interior group of its own). PC, release, 8 ms of loading a frame, each frame waiting for the GPU,
the loaders before and after alternated in one session alone on the machine, two runs of each
(`cargo test --release -p trino-app-pc recap -- --ignored --nocapture`):

| under the recap | before | after |
|---|---|---|
| frames until the street is ready | 7–9 | 105–114 |
| longest frame while it loads | 94–135 ms | 14–15 ms |
| first frame that draws the street, after the recap | 83–109 ms | 105–117 ms |
| a steady frame of the street | 52–58 ms | 52–58 ms |

The load itself is covered. The table's first frame of the street built pipelines: the boot's
plain `EVERYTHING` warm-up leaves the linear tier and the post stack's 32 bits to it. With the
level's own warm-up at the load's start (`ScenePlayer::warm_up`, the recap held until it is
done), that frame builds none (`pipes=0`; 24 without it, which the test's assert catches). The
warm-up names what the level draws with, its sun cascades too, and shows the renderer its
surfaces first, or the march of a parallax would be built in that frame. Measured on the
street of 2027-01-02, two runs:

| under the recap | first 3D frame of the street | a steady frame |
|---|---|---|
| CPU | 18–21 ms | 5–6.5 ms |
| of it `end_frame`'s uploads and submits | 11–14 ms | 0.9–1.3 ms |
| wait for the GPU | 19 ms | 6 ms |
| static shadow casters sent | 11 MB | none |
| frame time | 37–40 ms | about 11 ms |

Every frame under the recap stays at or below 14.3 ms. The one long frame left is the cut to
the street: it sends 11 MB of static shadow casters and makes the driver's first submit of the
level. Drawing the level once under the last panel moves that cost (32–47 ms) under a still
picture, and the cut to the street is 24–35 ms. Without a recap the longest frame while loading
went from 126–155 ms to 96–105 ms (the loader's measurement; 89–115 ms on that street). No asset alone
took more than the budget on the quiet machine. Over 40 synthetic textures of 1 MB the longest
pump is 8.5 ms (`group_stream.rs`).

**The room's group** (`old_street_room`, #380), PC release, 2027-01-02, two runs each
(`the_recap_covers_the_old_street_room_load`): under the recap it was ready after 48 and 362
frames, well before the cut, and alone after 2; no frame was over 16.7 ms up to the cut either
way, and the first frame inside takes 7.9 to 8.1 ms. In a browser: not measured, the web build
of the street plays no story.

**The Web** keeps its loader (it decodes and uploads in the pump). The same group loaded
over animation frames in Chromium on CI's software GPU, without drawing it: with block
compressed textures it is ready after 8 frames, the longest frame 19 ms against 17 ms
idle and the longest pump 15 ms; without (`noblocks`, RGBA8) after 12 frames, with a
pump of 53 ms and 8 frames over 20 ms. That one is over budget and is not fixed here.

**Consoles:** their loaders did not change, and were measured with a stand-in level group
only.
