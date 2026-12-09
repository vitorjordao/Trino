# Learning path

Nine levels, from running the demo to changing the engine. Each one has a goal, the
commands to run, the files to read, a small exercise on content that ships in this
repository, and a test for "you're done". Skip what you know; the levels build on each
other only loosely after level 2.

<img src="media/diagrams/learning-path.svg" width="860" alt="Diagram of nine levels on a path: 0 run it, 1 first game, 2 3D content, 3 gameplay, 4 players, 5 consoles, 6 performance, 7 online and shipping, 8 contributor; beginner levels in blue, intermediate in green, advanced in purple." />

*The path at a glance. Hand-written SVG (`docs/media/diagrams/learning-path.svg`).*

The companions: [FEATURES.md](FEATURES.md) says what exists, [COOKBOOK.md](COOKBOOK.md)
says which API to reach for (with code copied from the engine's own sources), and
[ARCHITECTURE.md](ARCHITECTURE.md) explains why it is built that way. If you work with an
AI agent, the skills in [`.agents/skills/`](../.agents/skills/) are the step-by-step
version of each level.

---

## Level 0: run it

**Goal:** play castle64 in three looks, open the editor, and see that everything you
change is a text file.

```sh
cargo xtask run pc                          # castle64 with the N64 look
TRINO_SIM=native cargo run -p trino-app-pc  # the PC's own picture
TRINO_SIM=3ds cargo run -p trino-app-pc     # both 3DS screens, the mouse is the stylus
cargo xtask editor .                        # the editor on the engine's own scenes
```

**Read:** the [README](../README.md), the controls in [AGENTS.md](../AGENTS.md) (A/B =
Z/X, stick = WASD, Start = Enter), [docs/README.md](README.md).

**Exercise:** in the editor, open `scenes/showcase.scene.ron`, drag a crate with the move
gizmo, save, and run `git diff scenes/showcase.scene.ron`. Switch the Game view between
N64, 3DS and PC and read the budget HUD. Then `git checkout scenes/showcase.scene.ron`.

**You're done when** you can say what the diff changed, and why the N64 budget line has a
CPU and an RSP column.

## Level 1: a first game, the `Game` trait

**Goal:** a project of your own that moves a sprite, plays a sound and draws text.

```sh
cargo xtask new space-cat --standalone ~/games/space-cat
cd ~/games/space-cat
cargo run -p space-cat-pc               # TRINO_SIM=n64 or 3ds for the console looks
cargo test                              # the template's tests
```

**Read:** the generated `game/src/lib.rs` (from
[`templates/new-game/src/lib.rs`](../templates/new-game/src/lib.rs)),
[`crates/core/src/game.rs`](../crates/core/src/game.rs) (the trait: `update_with`,
`update`, `render`), the `Renderer` trait in
[`crates/core/src/render.rs`](../crates/core/src/render.rs), and the cookbook's
[drawing](COOKBOOK.md#draw-a-sprite-and-text), [input](COOKBOOK.md#read-input) and
[sound](COOKBOOK.md#play-a-sound-and-music) recipes. Skill:
[`new-project`](../.agents/skills/new-project/SKILL.md).

**Exercise:** make the hero run twice as fast while B is held (`input.is_down(Button::B)`),
and draw the step count in a corner with `draw_text` and a `TextBuf` (castle64's HUD is
the model: [the recipe](COOKBOOK.md#draw-a-sprite-and-text)). Never use `std` in
`game/`: it must stay `no_std`.

**You're done when** it plays the same with `TRINO_SIM=n64`, `cargo test` passes and
`cargo clippy` is clean.

## Level 2: 3D content as text

**Goal:** models, fake objects and a scene you wrote by hand, checked before you run it.

```sh
cargo xtask model inspect models/robot --anim    # tris, joints, clips, N64 cost
cargo xtask scene check
cargo xtask scene budget scenes/showcase.scene.ron --platform n64
TRINO_SCENE=scenes/physics_playground.scene.ron cargo run -p trino-app-pc
```

**Read:** [ASSETS.md](ASSETS.md), the [`scene-authoring`](../.agents/skills/scene-authoring/SKILL.md)
and [`add-asset`](../.agents/skills/add-asset/SKILL.md) skills,
[`scenes/physics_playground.scene.ron`](../scenes/physics_playground.scene.ron), and the
cookbook's [model](COOKBOOK.md#draw-a-model-with-modelparams),
[camera and light](COOKBOOK.md#camera-and-light-every-frame) and
[scene](COOKBOOK.md#load-a-scene-at-run-time) recipes.

**Exercise:** in the editor, add a fake object (Create › Fake object, Shift+A) to a copy
of the physics playground, give it a material from `assets/materials/` and a per-platform
variant that hides it on the N64. Run the scene with `TRINO_SCENE=` while you edit the RON
file in a text editor: it reloads.

**You're done when** `cargo xtask scene check` is clean and `scene budget --platform n64`
shows your object's cost.

## Level 3: gameplay state, physics, animation

**Goal:** know where a game keeps its state, move a body with the character controller,
and drive a character from an animation graph.

```sh
cargo xtask physics query scenes/physics_playground.scene.ron --drop 0,5,0
cargo xtask physics check
cargo xtask anim list
cargo xtask anim check robot
```

**Read:** [ENTITIES.md](ENTITIES.md) (fixed game structs, `EntityStore`, why there is no
dynamic ECS) and the [`gameplay-state`](../.agents/skills/gameplay-state/SKILL.md) skill;
[ADR 0035](adr/0035-physics-2.md); `assets/anim/robot.anim.ron`; the
[`animation`](../.agents/skills/animation/SKILL.md) skill; the cookbook's
[controller](COOKBOOK.md#move-a-character-with-the-controller) and
[graph](COOKBOOK.md#play-an-animation-graph) recipes.

**Exercise:** in castle64 (`examples/castle64/src/lib.rs`), raise `STEP_HEIGHT` and watch
the player climb taller ledges (`cargo xtask run pc`); then run
`cargo test -p castle64`, where a bot plays the whole game, and see whether it still
finishes. In the showcase, find where the
robots' graph instances are created and updated (`start_robots`, `update`), and change a
transition in `assets/anim/robot.anim.ron`.

**You're done when** you can explain why castle64's enemies live in a fixed array, and
`cargo xtask anim check` passes on your edited graph.

## Level 4: players: UI, languages, accessibility, audio

**Goal:** the menus, texts and sounds a player meets, checked on every target.

```sh
cargo trino ui check                         # from your project (level 1)
cargo trino ui shot title --platform 3ds     # both 3DS screens, as a PNG
cargo trino i18n pseudo                      # long accented strings find tight boxes
cargo trino access check
cargo xtask audio report --platform n64      # from the engine
```

**Read:** the [`ui-authoring`](../.agents/skills/ui-authoring/SKILL.md),
[`localization`](../.agents/skills/localization/SKILL.md) and
[`accessibility`](../.agents/skills/accessibility/SKILL.md) skills;
[ACCESSIBILITY.md](ACCESSIBILITY.md); your project's `ui/*.ui.ron` and
`assets/i18n/en-US.ron`; the cookbook's [UI](COOKBOOK.md#drive-a-ui-screen-from-code) and
[Localizer](COOKBOOK.md#translate-with-localizer) recipes.

**Exercise:** add a "Credits" button to `ui/title.ui.ron` with a string key, translate it
in a second language file, and handle its click in `menu()`. Set the text scale to 200 %
in the Accessibility screen and check it still fits.

**You're done when** `ui check`, `i18n check` and `access check` are clean for every
platform your `trino.toml` lists.

## Level 5: the consoles and the Web

**Goal:** your game as a ROM in ares, a `.3dsx` in Azahar and a page in a browser, and
the budgets that decide what fits.

```sh
cargo xtask run n64            # Docker toolchain, then ares (or TRINO_ARES=docker)
cargo xtask test n64           # the self-test ROM: steps, golden frame, perf gates
cargo xtask run 3ds            # devkitPro, then Azahar
cargo xtask run web            # a local server with COOP/COEP, then the browser
TRINO_STRICT=1 TRINO_SIM=n64 cargo run -p trino-app-pc   # fail a frame that busts the N64
cargo trino build n64          # your project's ROM
```

**Read:** [PLATFORMS.md](PLATFORMS.md), [ARCHITECTURE.md › One API, four
platforms](ARCHITECTURE.md#one-api-four-platforms), the
[`build-n64`](../.agents/skills/build-n64/SKILL.md),
[`build-3ds`](../.agents/skills/build-3ds/SKILL.md),
[`build-web`](../.agents/skills/build-web/SKILL.md) and
[`run-emulator`](../.agents/skills/run-emulator/SKILL.md) skills; `Caps` in
[`crates/core/src/caps.rs`](../crates/core/src/caps.rs) and the
[platform-dependent behavior recipe](COOKBOOK.md#behave-differently-per-platform).

**Exercise:** run `cargo xtask test n64 --expansion-pak both` and find the `TRINO_HW` and
`TRINO_FRAME` lines in the log. Then, in the editor's Game view, switch the showcase to
"N64" and click a reason in the Inspector's platform budget to select the draws that left
the RSP.

**You're done when** your project boots in at least one emulator and you can read its
`TRINO_FRAME` line.

## Level 6: performance and memory

**Goal:** measure before you change, on the target that matters, and keep content in its
RAM budget.

```sh
cargo xtask run pc --trace                       # target/traces/pc-trace.json at exit
cargo xtask test n64 --trace                     # zones from ares
cargo xtask trace report target/traces/n64-trace.json
cargo xtask assets report --platform n64 --tier base
cargo xtask perf ab --base main --control        # N64 A/B over code layouts
```

**Read:** the [`profiling`](../.agents/skills/profiling/SKILL.md) and
[`n64-performance`](../.agents/skills/n64-performance/SKILL.md) skills, ADRs
[0022](adr/0022-asset-groups-and-memory.md), [0030](adr/0030-unified-profiler.md),
[0038](adr/0038-performance-instrumentation.md), and the N64 pitfalls in
[AGENTS.md](../AGENTS.md#pitfalls) (code layout moves timings ~20 %).

**Exercise:** move one of castle64's levels' models into an asset group (`cargo xtask
assets group models/x level1`), load it from the game with `Platform::load_group`, and
check `assets check` and the editor's Memory tab. Put a `zone!` around castle64's enemy
loop and find it in Perfetto.

**You're done when** you can quote a before/after table for a change and say whether it
is above the layout noise.

## Level 7: replays, netplay, shipping

**Goal:** a session that replays bit for bit, two instances online, and a package a
player can run.

```sh
TRINO_RECORD=run.trec TRINO_BOT=green cargo run -p trino-app-pc
cargo xtask replay check run.trec --platforms pc
cargo xtask net local --game solid-eleven --sim latency=80,jitter=10,loss=3
cargo trino package pc --smoke                   # from your project
cargo xtask services check
```

**Read:** [ENTITIES.md](ENTITIES.md) (state that hashes and snapshots), the
[`netplay`](../.agents/skills/netplay/SKILL.md),
[`shipping`](../.agents/skills/shipping/SKILL.md) and
[`robustness`](../.agents/skills/robustness/SKILL.md) skills;
[SHIPPING.md](SHIPPING.md); the cookbook's [save recipe](COOKBOOK.md#save-progress).

**Exercise:** give your level-1 game a `state_hash` (hash its fields with `StateHasher`),
record a session, change a constant and watch the replay name the first frame that
differs. Corrupt your save on purpose with `cargo xtask save corrupt` and read what
`save_status` reports at the next start.

**You're done when** a recording replays on the PC with the same final hash, and `package
pc --smoke` runs your game from outside the repository.

## Level 8: contributing to the engine

**Goal:** add or change an engine feature end to end, on every backend, with its tests
and docs.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo xtask test n64 --expansion-pak both && cargo xtask test 3ds && cargo xtask test web
cargo xtask agents sync
```

**Read:** the [`engine-feature`](../.agents/skills/engine-feature/SKILL.md) and
[`test-all`](../.agents/skills/test-all/SKILL.md) skills, [TESTING.md](TESTING.md) (the
feature → test matrix a guard test keeps honest), the dependency rule and the N64 design
ceiling in [ARCHITECTURE.md](ARCHITECTURE.md), and every Pitfall in
[AGENTS.md](../AGENTS.md#pitfalls) your change touches.

**Exercise:** pick a small item from [BACKLOG.md](BACKLOG.md). Write its core API, a step in
`castle64::selftest` (the same code on PC, in ares and in Azahar), a row in TESTING.md and
the docs. If a cookbook recipe should show it, mark the source lines with `// snippet:
<name>` and `// snippet: end` and quote them in [COOKBOOK.md](COOKBOOK.md) under a
`<!-- snippet: <path>#<name> -->` line: `cargo test -p xtask --test doc_snippets` keeps
the two equal.

**You're done when** CI's gates pass locally, the goldens your change touches are
re-blessed on purpose and reviewed, and what the work taught you is written into the
skill that owns it (the knowledge loop in AGENTS.md).
