---
name: ui-authoring
description: Build menus, HUDs, dialogs and options pages for Trino games as `ui/*.ui.ron` screens — the same files the editor's UI tab edits — laid out per target (N64 overscan, 3DS touch screen, PC 1080p/4K/21:9, a phone's notch), checked with `cargo xtask ui check`, seen with `ui shot`, driven from game code with `ScreenBlob` + `Ui`. Use for "make a title/pause/options screen", "add a button", "translate the menu", "the pad can't reach X", "text overflows", or porting a hand-drawn menu.
---

# ui-authoring (screens as text)

A screen is a RON file in the project's `ui/` folder (ADR 0024, `docs/ASSETS.md` › UI
screens has the whole format). The asset bake turns it into the `ui/<name>` blob on every
target, string tables `assets/i18n/<lang>.ron` into `i18n/<lang>` blobs; no manifest entry.
A running PC game, the editor's UI tab and an agent editing the file all see the same thing.
Translations, plurals, number formats and per-language fonts are the `localization`
skill's (`cargo xtask i18n check` audits every screen in every language too).

## The loop

1. Edit `ui/<name>.ui.ron` (start from `templates/standalone/ui/{title,pause,options,controls}.ui.ron`).
2. `cargo xtask ui check <name> --json` — exit 0 means every target × language is clean:
   - `the pad cannot reach this control` — an error on the N64 and the 3DS: move it in
     line with the others or add a `nav: (down: "id")` override;
   - `N nodes laid out: over the target's 64 (Caps::max_ui_nodes)` / `max_ui_draws` —
     fewer list rows, fewer nodes, shorter texts (every glyph is a draw);
   - `text overflows its W×H box` — in which `[platform]` and language; widen the box,
     `overflow: Ellipsis` (a choice, not an error), or `Wrap`;
   - `font X has no glyph for 'ã'` — the font (trino5x7 is ASCII) or the text;
   - `key "x" is in no table` — add it to `assets/i18n/<lang>.ron` (`localization`);
   - `overlaps Button "a"` — two controls share pixels, so a click or a tap is ambiguous;
   - `sprites/x is not in the project's manifest` (or a model) — declare it (`add-asset`).
   Warnings fail the check too.
3. `cargo xtask ui shot <name> --platform n64|3ds|pc|web [--size 2560x1080] [--lang pt-BR]
   [--focus quit] --out x.png` and *look* (the 3DS shot stacks both screens).
4. `cargo xtask test` — the goldens hold the starter screens.

## Writing screens that work everywhere

- Design at the reference size (320×240 by default). Integer scaling makes 1080p ×4,
  4K ×9; extra width (21:9) goes to the sides, so anchor HUD corners with `anchor:
  TopRight` etc., not offsets from the left.
- Backgrounds get `bleed: true` (they cover the N64's 16×12 overscan margin; content must
  not). Never put a control under `bleed`.
- One file serves the 3DS and everyone else: `screen: Bottom` puts a node on the touch
  screen and on the main screen elsewhere. Hints per input: `visible_on: [N64, N3ds]`
  ("press START") vs `[Pc, Web]` ("click").
- Kinds with settings need `()` even without any: `Stack()`, `Grid()`, `Rect()`,
  `Slider()`. Unknown fields are errors (a typo would otherwise vanish on the editor's save).
- `Button` text is centered by default (`align: Auto`); `text: "Volume"` on a slider shows
  `Volume 7` (the bound value is appended; `{}` places it).
- `preview: {"volume": Int(7), "music": Bool(true), "rows": Int(3)}` is what tools show;
  the game sets the real values.
- **Screens grow with the player's text (issues #60 and #95, `accessibility` skill):** give
  controls `min: (w, h)` and `padding`, not fixed `size: (Px(w), Px(h))` — the same
  picture at 100 % (the starter screens kept their goldens) and room at 200 % — and put
  long lists in `Scroll(..)` with `max: (0, h)`. When a dense broadcast screen cannot simply
  stretch at 200 %, use `visible_if: "small"` for the 100 % branch and `visible_if: "big"`
  for the reflowed 200 % branch (with `"small": Bool(true), "big": Bool(false)` in
  `preview`): `trino_scene::ui::apply_access_preview` toggles those keys automatically when
  `text_scale >= 1.5` in `access check`, `ui shot` and the editor. `cargo xtask access check`
  lays every screen out at 200 % and fails overflow and nodes past the N64's safe area
  (children clipped inside a `Scroll`/`List` are excluded via `Ui::is_hidden`).
- **Partly visible children of a `Scroll` (ADR 0062):** drawn under a scissor where
  `Caps::scissor` (PC, Web), not at all on the consoles. The pointer reaches the part that
  shows. `rect_of_item` still answers `None` for them: a game drawing art or its own tap
  targets over rows uses `rect_and_clip_of_item` (scissor the art, intersect the hit box).
- **Controller families (`PadFamily`, issue #86, ADR 0028):** `Platform::gamepad_family()`
  returns `Option<PadFamily>` (`N64`, `N3ds`, `Xbox`, `PlayStation`, `Nintendo`,
  `EightBitDo`, `Generic`), overridable via `TRINO_PAD=ps|switch|8bitdo|xbox|n64|3ds` on PC
  and `?pad=` on the Web. Use `pad.glyph(btn)` and `pad.swap_ab_xy()` so footer prompts and
  controller diagrams show PlayStation symbols (`× ○ □ △`) or Nintendo/8BitDo swapped
  `B/A/Y/X` labels while keeping positional physical bindings.
- **Stereo depth (issue #63):** `depth: 6` floats a node and its children 6 px of
  parallax out of the 3DS top screen at the full 3D slider (negative sinks them; 0
  inherits the parent's). Only the 3DS top screen shows it; the touch screen and every
  other target draw it flat. See it with `cargo xtask ui shot <screen> --platform 3ds
  --stereo anaglyph` (red fringe right of a floating node, cyan left). Keep a HUD's
  depth small (4–8 px): big parallax on text tires the eyes. TUIL v3 carries it.
- `cvd_icon: "sprites/x"` on a node shows that sprite at its right end while the
  player's color-vision mode is on (a pattern for a colored marker).
- Draw with the player's settings: `UiEnv::of(r).with_access(&platform.access())`
  (text scale, high contrast, icons); the project's high-contrast theme is
  `ui/themes/high_contrast.ron` (`with_contrast_theme`).

## Driving a screen from game code

```rust
// fields: pause: ScreenBlob (ScreenBlob::new("pause")), strings: StringsBlob, ui: Ui<32>
fn update_with(&mut self, platform: &mut dyn Platform, input: &InputState, audio: &mut dyn Audio, dt: f32) {
    self.pause.get(platform);            // the platform exists only here; re-parses after a live edit
    self.strings.get(platform);
    self.interface_scale = platform.display().map_or(1.0, |d| d.settings.interface_scale());
    self.update(input, audio, dt);
}
// in update:
if let Some(screen) = self.pause.screen() {
    for e in self.ui.update(screen, input, &self.prev, dt).iter() {
        match e {
            UiEvent::Click { action: "resume", .. } | UiEvent::Back { .. } => self.go(Mode::Play),
            _ => {}
        }
    }
}
// in render, after the world:
let env = UiEnv::of(renderer).with_interface_scale(self.interface_scale);
match self.strings.table() {
    Some(t) => self.ui.draw(renderer, screen, &env.with_strings(t)),
    None => self.ui.draw(renderer, screen, &env),
}
```

- `ui.reset()` when switching screens (focus back to the first control).
- Values: `ui.set("volume", 7)`, `set_bool`, `set_text`, `set_item(key, row, v)` for list
  rows; toggles and sliders write theirs back (`UiEvent::Changed`).
- `Ui<N>`: `N` laid-out slots (list rows count each); `Ui<16>` is ~2 KB. Too small drops
  nodes and `stats().dropped` says so.
- A game without blobs (its tests run without a platform, like Solid Eleven) exports:
  `cargo xtask ui export ui/pause.ui.ron src/ui/pause_gen.rs` and
  `pub mod pause_gen { include!("pause_gen.rs"); }` — `include!` keeps rustfmt off it.
  Re-export after every edit of the RON.
- A game with its own translations implements `UiStrings` (Solid Eleven's `UiTr` maps
  keys to its `tr(lang, S)`; `revision` changes with the language so the layout reruns).
- `Ui::update` before any draw lays out headless, so unit tests can press buttons through
  a menu with no renderer.

## Per target

| | Screen(s) | Safe area | Budget (nodes / draws) | Input |
|---|---|---|---|---|
| N64 | 320×240 | 16×12 | 64 / 384 | D-pad, stick, C buttons, A/B |
| 3DS | 400×240 + 320×240 touch | 0 | 128 / 2048 | pad + taps on the bottom screen |
| PC | the window (1080p ×4, 4K ×9) | 0 | 512 / 16384 | pad, keyboard (Enter/Escape), mouse |
| Web | the canvas | CSS `env(safe-area-inset-*)` | 512 / 16384 | pad, keyboard, mouse, touch |

## Story scenes (`stories/*.story.ron`, ADR 0136)

Painted panels with camera moves, captions, voice and music. Same shape as a screen: RON
→ `stories/<name>` blob on every target, no manifest entry. Art and voices are ordinary
manifest assets.

```
cargo xtask story check [name..] [--platform p] [--json]
cargo xtask story shot <name> [--platform p --lang l --panel n --at s --captions --reduce-motion --out x.png]
cargo xtask story play <name> [--lang l]          # a window, with sound
cargo xtask story play <name> --headless --json   # the timeline and its hash
```

A caption is drawn in `fonts/trino5x7` unless the story names a `font`; the demo uses
`fonts/i18n` (`chars = "auto"`), which has the glyphs of every string table.

The editor's Story tab (Window menu, or `TRINO_EDITOR_TAB=story`) has the panel list, a
time bar and the picture per platform. The demo is `stories/lamplighter.story.ron`.

```ron
(
    music: Some("music/theme"), skippable: true,
    panels: [(
        layers: [(image: "sprites/street", depth: 1.0), (image: "sprites/man", depth: 0.2)],
        camera: [(t: 0.0, at: (0.0, 0.0), zoom: 1.0), (t: 6.0, at: (0.05, 0.0), zoom: 1.15)],
        text: "story.lamp.p1", voice: Some("sounds/p1"), voices: [("pt-BR", "sounds/p1_pt")],
        hold: Voice, enter: Fade(0.6), group: Some("story_p1"),
    )],
)
```

- `depth` 1.0 is far, 0.0 near. The first layer must cover the screen at every camera key
  (`check` warns).
- `hold`: `Voice` (default with a voice), `Time(s)` (default 5 s without), `Input`.
- `voice_language: "en-US"` says what the default `voice`s speak (left out: the project's
  default language). A player whose language has no recording hears the default one and
  reads the caption, whatever the caption setting says.
- One asset group per panel, holding its images and voices.
- The N64 draws two layers (its bake and `check` refuse more): give it a merged one with
  `visible_on: [N64]` and keep the others off it. Layers are `CI8` there, about 160×120.
- Game code: `StoryBlob::new("name")`, `StoryPlayer::start(Some(level_group))` to cover a
  load, `StoryButtons::from_pads`, `update`, `draw` after `begin_frame` before any other
  draw of that frame.
- On the PC and the Web, ask `Renderer::precompile` for the level's own passes as its load
  starts (`with_linear`, `with_precision`, `with_surfaces`) and hold the recap until they
  are built (`set_hold(!renderer.precompile_status().is_done())`): else its first frame
  builds them.
- The engine's `story` self-test step runs on the N64 only with
  `TRINO_N64_STORY=1 cargo xtask test n64 --expansion-pak on` (its golden too).
- The panels' groups are asked with `Platform::load_group_for(group, GroupHolder::Story)`:
  the loader sets a level aside, keeps what it read and takes it up after. Ask your own
  level with `load_group`. A group goes when its last holder lets go (the game, the cells,
  a story).
- The timeline is `dt` only. Don't read the audio clock; replacing a voice means a rebake.
- A recording is exact only over the same loads. On the PC a recording, its replay and a
  smoke run wait for every load, so they agree; on the Web and the consoles, and in a
  crash report's tail, the frames a load takes differ, and A or skip pressed during one is
  part of the replay. Record a story from `start(None)` with its groups already loaded
  when that matters.

## Verifying engine-side UI changes

- Core: `cargo test -p trino-core --test ui`; formats and audit: `cargo test -p
  trino-scene --test ui`; bake: `cargo test -p trino-asset-pipeline --test ui_bake`;
  CLI: `cargo test -p xtask --test ui_cli`; goldens: `cargo test -p xtask --test
  ui_goldens` (`TRINO_BLESS=1` rewrites `tests/golden/pc/ui_*.png` — only when the change
  is intended).
- The self-test step `ui layout` (`castle64::selftest::ui_layout`, screen
  `ui/selftest.ui.ron`) runs on the PC profiles (`engine_checks`), ares, Azahar and the
  browsers (where the pixel probes report skipped: no synchronous read-back).
- A `Model3d` node sets its own camera: draw screens after the world's 3D.
- **The UI's code is one copy for every size** (#112): `Ui<N>` derefs to
  `UiCore<[SlotData]>`. New methods go on `impl UiCore<[SlotData]>`, never on
  `impl<const N: usize> Ui<N>` (each `N` would duplicate them: a `Ui<128>` was 60 KB
  of N64 code). `crates/core/tests/ui.rs::every_size_lays_out_and_draws_the_same_screen`
  holds sizes 3, 8, 64 and 128 to the same layout.
