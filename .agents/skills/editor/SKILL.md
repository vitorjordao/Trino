---
name: editor
description: Run, drive and observe the Trino editor (Scene/Game views, hierarchy, inspector, assets, prefabs, materials, fake objects) — including headless-friendly hooks to screenshot the UI, preselect entities and mirror the console to stderr so an AI agent can see what a human sees. Use for "open the editor", "show me the scene", "screenshot the UI", or when changing editor code.
---

# editor

```
cargo xtask editor                    # the project launcher (= cargo run -p trino-editor)
cargo xtask editor <dir>              # straight into the project at <dir>
cargo xtask editor .                  # the engine's own content, as before the launcher
cargo trino editor                    # inside a standalone project: that project
cargo xtask install                   # a user's install: applications-menu entry, follows main
cargo xtask update [--check]          # pull main and rebuild that install (Help › Check for Updates)
cargo xtask uninstall
```

The editor works relative to the project folder, which becomes the working directory.
Which scene opens (`scenes::first`, unit-tested):

1. `TRINO_EDITOR_SCENE=scenes/x.scene.ron`, when set;
2. the scene last in front in this project (`target/editor/last-scene.txt`), **only in
   a person's start**: a run with any `TRINO_EDITOR_*` hook is *scripted*
   (`main.rs::scripted`) and skips this, so an agent's screenshot never depends on what
   someone had open;
3. `scenes/showcase.scene.ron` when the project has it (the engine's content);
4. the project's first scene by name, else a new `scenes/main.scene.ron`.

A scene that fails to parse is never bound to an empty document: the editor opens
`scenes/untitled.scene.ron` (unsaved) and logs the error, so a save can't erase the
broken file.

## Unity-style shell (`app.rs`, `scenes.rs`, `unity.rs`, `update.rs`)

The editor follows Unity's layout so a Unity user needs no relearning; the guide for
them is `docs/unity/README.md` and **Help › Coming from Unity** shows the same tables
(`unity::SECTIONS`; a test fails when a row is missing from the guide).

- **Menus:** File (New Scene, Open Scene, Scenes in This Project, Save, Save As, Save
  All, Revert, Build, Export, Open Project, Exit), Edit (undo, selection, clipboard,
  Play, Scene Settings, Project Settings, palette, shortcuts), Assets (Create,
  Show in File Manager), GameObject (Create Empty / Child, Create, Move To View, Align
  With View, Align View to Selected, Game Camera, Arrange), Window (Layouts › Default,
  every tab), View, Help (the Unity sheet, shortcuts, docs, updates). Every entry
  pushes a `Cmd`, and the palette (Ctrl+K) lists them.
- **Scenes:** each open scene is a tab with its own Scene view camera
  (`App::scene_cams`). `Cmd::OpenScene` normalizes the path (one tab per file) and
  parses before it changes anything. `Cmd::NewScene` keeps the scene in front in its
  tab, unsaved edits included. `Cmd::SaveSceneAs` refuses an existing file, and the
  dialog stays open with the reason (`App::dialog_error`). `Cmd::Revert` reloads the
  file as one undo step. Scenes in background tabs follow their files too.
- **Finding scenes:** `scenes::list` returns the project's `scenes/**` first, then
  every other `*.scene.ron` in the project (a game's `docs/`, fixtures), skipping
  `target`, hidden folders, `node_modules`, `dist` and an engine checked out as
  `engine/`; a linked folder is not walked (someone else's tree, maybe a loop), but
  for a linked `scenes/`. Open Scene, File › Scenes in This Project and the palette
  show them all. Anything asked every frame calls `list_cached`: the list as last
  walked, refreshed by a thread a second later, so a frame never waits on the disk. A
  project never opens a scene outside `scenes/` by itself (`scenes::first`). A scene
  opened from elsewhere gets its folder watched (`scenes::folder_to_watch` over
  `App::watched`, what the watcher really registered; the project's root for a scene
  there), so it follows outside edits like the rest. An empty scene's Hierarchy
  offers the project's other scenes and says when Play runs the game instead.
- **Scene tabs fit the toolbar:** it shows the open scenes it has room for (measured,
  `App::toolbar`) and keeps the rest in a "N more" menu; a project with 25 scenes
  open used to push them off the window. Anything new in that row must leave them
  room, or be measured the same way.
- **Costs follow the project's platforms:** `App::ships` (`budget::Ships::of`,
  `[project] platforms`) hides a console's cost where the project does not ship on
  it: a model's "N64 µs/draw" row, and the Game view HUD's N64, 3DS and Web lines
  (`budget::platform_lines_on`), which come back while the Game view previews that
  console. The Inspector's Platform budget section still lists every platform.
- **Leaving:** Exit, Open Project and the window's close button go through
  `App::leave`: with unsaved documents a modal lists them (Save / Don't Save /
  Cancel). Closing a background tab with edits asks the same way (`Leave::Tab`),
  never a silent save. While the question shows, the scene's shortcuts wait. Scripted
  runs (`!scenes::interactive()`) are never held.
- **Problems** (`panels/problems.rs`, Window › Problems, ADR 0104): what is wrong with the open
  document as it is edited, plus `scene check` over the file at each save (on a thread) and over
  every scene under `scenes/` with **Check all scenes**. A click selects and frames the entity, opening its scene or
  prefab first. The rules are `trino_asset_pipeline::scene_check`, the ones of `cargo xtask scene
  check`: add a rule there, never in the panel.
- **Edits kept on the side** (`autosave.rs`, ADR 0104): the documents with unsaved edits are written
  as each edit ends to `target/editor/autosave/<session>/`, never over the scene. After a crash the next
  start asks to recover them (unsaved, one undo step) or discard them.
  `TRINO_EDITOR_AUTOSAVE=<seconds>|off` sets how long an edit still in the hand may wait (20);
  a scripted run keeps nothing unless it is set. A window that ends without the "unsaved changes"
  question answered (`App::on_exit` with `close_confirmed` false) keeps the copy.
- **One project per process:** File › Open Project goes back to the launcher, and the
  project picked there opens in a new editor process (`main.rs::respawn`). The first
  project's worker threads (bakes, memory plans) read paths relative to the working
  directory, so it is never moved a second time.
- **Play** (`app::play_command`, unit-tested): in the engine checkout `cargo run -p
  trino-app-pc`; in a project the game is its desktop crate (`[pc] package`, default
  `<name>-pc`) and a scene plays in the engine's scene player built with
  `--manifest-path <engine>/Cargo.toml`, run in the project's folder.
  - **The game's binary is named** when the crate has several (`ship::pc_bin`,
    `PcBin::run_args`: the `[[bin]]` at `src/main.rs`, else the one named like the
    project or the package): `cargo run -p x-pc` alone fails with "could not determine
    which binary to run". xtask's `run pc`, `headless run`, `replay run`, `quality
    bench` and `net local` use the same rule (`Project::pc_bin_flag`).
  - **What the button runs** (`play_game.rs`, `App::play_mode`): Play here, the open scene in
    the scene player, the project's game on the open scene (the default where the project has one,
    `App::has_game`), or the game from its own beginning. The caret menu picks, the button repeats
    the pick, and `target/editor/play.txt` keeps it per project (interactive runs only).
  - **The game on the open scene** (ADR 0100, `docs/PLAY_FROM_EDITOR.md`): the editor sets
    `TRINO_PLAY_*` (scene, file, point, entity) and writes Pause / Step (F9 / F10) into
    `target/editor/play-control-<pid>.txt`. The names and the file's text are
    `trino_platform_pc::play_link`'s, which the runner reads them with: change both ends there. The
    buttons are on only after the game's line `TRINO_PLAY_CONTROLS` (`GameProcess::listen_for`,
    looked for before a flood of lines is cut).
  - **`[editor] after_save`** (`after_save.rs`, parsed by `asset-pipeline/src/editor_config.rs`): the
    project's command after a save by the person. Every place that writes a scene or a prefab for them
    calls `AfterSave::saved`; a new one must too, and joins
    `ui_tests_play.rs::every_save_of_a_scene_or_a_prefab_tells_the_command`. It never runs before Allow
    (the Console's button), and the answer is in the user's config folder, shared by every open editor:
    read again before each run, changed under a lock. `TRINO_EDITOR_AFTER_SAVE=allow` for a script. Play
    waits for it (`App::play_waits`) and does not start on what it failed to make
    (`App::launch_if_made`); leaving waits too (`App::closing_waits`). While it runs the window asks for
    frames (`AfterSave::needs_a_frame`): nothing else draws a still editor. A file leaves `unmade` only
    with a run that was told of it (a command without `{files}` has `TRINO_SAVED`).
  - **What a program leaves behind may still hold its last lines** (`exec > >(tee log)`): end a process
    group after its pipes are read to the end or were quiet, never when its leader ends
    (`GameProcess::reap`), and say so when lines may be missing. A test of it needs a helper that is slow
    on purpose: with a plain `tee` the loss shows in a third of the runs.
  - **The run is a `GameProcess`** (`game_process.rs`): its stdout and stderr go to
    the Console (cargo's build lines too), the toolbar says `building` until cargo's
    `Running` line (`ready_at` names another line: Run in Browser waits for `[web]
    serving`), and an exit that is not a success raises a toast with the first `error`
    line. Never spawn Play with inherited or null pipes again: a build that failed
    used to say "started" and nothing else.
    - It leads its own process group, and Stop (or dropping it) ends the whole
      group: cargo's compiler jobs when stopped mid-build, a helper the game
      started. On Windows `taskkill /T` does it (cargo starts the game as a child
      there; not run in CI). On Linux it also dies with the editor.
    - `poll` never waits (a frame calls it): after the exit it reads the last lines
      for up to half a second of frames, then reports the end even if something
      still holds the pipes.
    - It runs with `CARGO_TERM_COLOR=never`, and color codes are stripped anyway.
    - The Console shows up to 120 of its lines a second (errors always) and counts
      the rest; a process's lines are `Log::output` entries, capped apart, so a
      game that logs every frame never pushes the editor's own entries out.
  - **The toolbar's texts read `App::game_command`** (what Play would run, read from
    the project's files at most every two seconds), never `play_command` in a frame;
    `App::project_settings_changed` refreshes it, `has_game` and `ships` when
    `trino.toml` changes.
  - **The Game view starts on the project's platform** (`app::start_profile`:
    `[project] platforms` without `n64` starts on its first one), and Play passes the
    Game view's look as `TRINO_SIM`.
- **Tabs a project has nothing for are not offered** (`Tab::offered`): the Level tab
  paints `examples/platformer/src/level1.txt`, which only the engine checkout has.
- **The Animation tab follows the selection** (`anim_panel.rs`, `AnimPanel::followed`):
  an animated model selected in the Hierarchy or in Assets becomes the tab's model
  each time the selection changes; the tab's own picker (searchable past 12 models)
  holds until the next change. A selected model with no skeleton or no clips leaves
  the tab on the last animated one, and a notice names both: silent, it read as "the
  tab ignores what I pick" (a real project had 2 animated models in 42). The picker
  says how many models it leaves out.
- **Opening a project bakes only what changed** (`Project::open_assets`, the
  pipeline's `bake_if_stale`, `crates/asset-pipeline/src/stamp.rs`): a stamp beside
  the baked folder (`target/assets/pc.trino-stamp`) records the bake's inputs
  (`assets/`, `ui/`, `trino.toml`; `scenes/`, `prefabs/` and materials only for a
  project with `[scenes.*]`), the baked files and the program that baked. All three
  unchanged: the folder is loaded as it is ("assets are up to date" in the Console).
  The watcher's rebakes keep the stamp current; **Assets › Reimport All** and the
  Console's Re-bake always bake, and say so when the bake fails ("the bake failed: see
  the Console"). A manifest path with a `..` step or an absolute one turns the skip
  off for that project; a `.gltf` whose own `uri` leaves `assets/` is not seen
  (Reimport All). A real project opened in 77 s every time before
  (29 font sizes measured one after the other; fonts now bake on the workers too).
  When something did change, only the assets it reaches bake (the bake record, ADR 0064;
  Reimport All bakes them all).
  A new file a bake reads outside those folders goes into `stamp::inputs`, or its
  edit while the editor is closed is not seen until the next change.
- **A project may have thousands of assets** (ADR 0111). The Assets grid lays out the rows in view
  and keeps its list (`panels/assets.rs::Listing`: give it a revision for anything new it is made
  from). A picture is made only for what says it is shown (`App::wanted`, `pictures.rs`): a panel that
  shows a thumbnail asks for it every frame, or it stays a glyph. A renderer of the editor's takes
  `viewport::meshes_when_drawn` before its first mesh. Nothing that costs per asset belongs in a frame.
- **The clipboard keys are events, not keys.** The window layer (egui-winit) turns
  Ctrl+C, Ctrl+X and Ctrl+V into `Event::Copy`, `Event::Cut` and `Event::Paste(text)`
  and never sends the key, so `consume_shortcut(COMMAND, Key::C)` only ever matched a
  test's injected key: copy and paste did nothing for a person until a real keyboard
  was tried. `App::shortcuts` reads the events (`clipboard_keys`; not while a label's
  text is selected), `handle_paste` takes a typed Paste outside a text field, a dialog
  or the palette. Test such a shortcut with `h.event(egui::Event::Copy)`, not
  `key_press_modifiers`.
- **Updates** (`update.rs`, the `trino-install` crate): a managed install (`cargo xtask
  install`) checks `main`, updates and restarts from Help › Check for Updates or the
  launcher; a development checkout is only told that `origin/main` moved. A person's
  start checks once with `git ls-remote`; scripted runs and tests never ask the
  network; `TRINO_EDITOR_UPDATE=off` turns the automatic check off. The install's
  record keeps `built`, the commit the binary was built from, written only after a
  build succeeded: a checkout ahead of it (an update stopped while it built) reads
  `UpdateState::NeedsBuild`, and the next update builds without a new commit.
- **The guide's media** (`docs/unity/media/`): `docs/unity/media/make.sh` records them
  from the real editor (`ui_tests_shell.rs::unity_guide_media`: stills, and clips with
  a drawn pointer and caption) and encodes them with ffmpeg. Rerun it after a visible
  change to the menus or the Scene view.

## Project launcher (`launcher.rs`, `recent.rs`)

- **When it shows:** with no project argument. A hook that acts on an open scene
  skips it and opens the working directory as before. The hooks are
  `TRINO_EDITOR_SCENE`, `SELECT`, `TAB`, `OPEN`, `PLAY`, `INSPECT`, `ANIM`,
  `ANIM_VIEW`, `PALETTE`, `GAME`, `LOD_PREVIEW`, `UI`, `TRACE` and `TRACE_B`, among
  others (`main.rs::EDITOR_HOOKS` is the list).
  `--launcher` or `TRINO_EDITOR_LAUNCHER=1` always show it. The rule is
  `main.rs::start`, unit-tested.
- **Recent projects:** each row shows the name, the path (elided at the start), the
  time since it was last opened, **Open**, and **Forget** (×).
  - They are kept in `recent-projects.txt`, one `<unix secs>\t<path>` per line,
    newest first, 12 at most. Lines that don't parse are dropped.
  - The file lives in `$XDG_CONFIG_HOME/trino` or `~/.config/trino` (Linux),
    `~/Library/Application Support/trino` (macOS) or `%APPDATA%\trino` (Windows).
    It never lives in a repository.
  - `TRINO_EDITOR_RECENT=<file>` moves it. Tests and screenshots must set it, so
    they never touch the real one.
- **Open existing:** a path field, checked by `launcher::check_project`.
  - It needs a folder with a `trino.toml`, or an `assets/manifest.toml` (the
    engine).
  - **Engine demo scenes** opens the engine checkout.
- **Create new project:** name, folder and template (Blank, or based on the castle64
  or showcase demo).
  - It calls `trino_scaffold::scaffold`, the same code as
    `cargo xtask new --standalone --template`, then opens the result.
  - Templates come from `$TRINO_ENGINE` or the checkout the editor was built in.
    Without one the Create button is disabled and a warning says why.
- **Under the title:** this editor's version with its update state, **Updates** (the
  window of `update::window`) and **Coming from Unity** (opens the guide).
- **Opening screen:** `Screen::Opening` shows "Opening <name>" for three frames
  before `App::open` blocks on the asset bake (minutes for a big project's 3000
  assets). A scripted start opens at once, so hooks count frames from the editor's
  first, as before.
- **Opening is in-process:** `enter_project` changes the working directory and
  records the recent entry, then `App::open(ctx, render_state)` builds the editor.
  `App::new(cc)` is a thin wrapper over it, which the kittest flows use. The
  launcher runs the screenshot and smoke hooks itself (`app::screenshot_hook`).
- **Glyphs:** the editor's fonts have no `→`. It drew a box in the launcher's first
  screenshot, so write words or use a Phosphor icon.
- **Screenshots after a change:** run `cargo build -p trino-editor` first.
  `cargo test` and `clippy` leave the old `target/debug/trino-editor` in place, and
  the hooks then capture the old UI.
- **No stray folders:** the watcher no longer creates `examples/platformer/src` in a
  project that lacks it. The Level tab then shows its "file not found" note.

Screenshot of the launcher:

```
TRINO_EDITOR_LAUNCHER=1 TRINO_EDITOR_RECENT=target/recent-demo.txt \
TRINO_EDITOR_SCREENSHOT=target/launcher.png TRINO_EDITOR_SCREENSHOT_FRAME=10 cargo run -p trino-editor
```

## Hooks for agents and tests

| Env var | Effect |
|---|---|
| `TRINO_EDITOR_SCREENSHOT=out.png` | save a PNG of the whole window, then exit |
| `TRINO_EDITOR_SCREENSHOT_FRAME=N` | …after N frames (default 30; use ~60 so thumbnails finish) |
| `TRINO_EDITOR_SELECT=<name>[,<name>…]` | start with those entities selected (the first is active; gizmo + inspector visible) |
| `TRINO_EDITOR_TAB=scene\|game\|level\|animation\|kit\|mixer\|quality\|memory\|accessibility\|ui\|localization\|project\|profiler\|net\|saves` | focused center tab (`mixer`, `quality`, `memory`, `accessibility`: the bottom dock's Mixer, Quality or Memory tab; `project`: the Project tab; `profiler`: the Profiler tab; `net`: the Net tab, `saves`: the Saves tab, both opened on demand) |
| `TRINO_EDITOR_REPLAY=<file.trec>` | Play here replays it in the Game view (`TRINO_EDITOR_REPLAY_FRAME=N`: seeks there, paused); `TRINO_EDITOR_PLAY=record` starts recording; `TRINO_EDITOR_PLAYERS=1..4` simulated local seats (issue #67) |
| `TRINO_EDITOR_TRACE=<file>[@session]` | the Profiler tab opens that trace (relative to the project, e.g. `target/traces/n64-trace.json@n64-hub`) as trace A on that session, and comes to front |
| `TRINO_EDITOR_TRACE_B=<file>[@session]` | …and that one as trace B (compare); without `@session` B pairs with A's session (`pair_sessions`) |
| `TRINO_EDITOR_PROFILER=timeline\|reports\|ab` | the Profiler's view (issue #79): the trace timeline, console perf reports with the live PC frame, or an A/B over layouts |
| `TRINO_EDITOR_PERF=<file>` / `TRINO_EDITOR_PERF_B=<file>` | the Reports view's report A / B (relative to the project, e.g. `target/perf/n64-hub.json`); without it A is the first file of `target/perf/` |
| `TRINO_EDITOR_AB=<file>` | the A/B view's report (default the first of `target/perf-ab/` and `target/perf/`) |
| `TRINO_EDITOR_PROJECT_PAGE=packaging` | the Project tab opens on Packaging (default Achievements); `=physics` on the collision layers and their matrix (issue #66) |
| `TRINO_EDITOR_DOORS=open` | Every door shown open in the views, its `leaf:` models hidden (issue #377; View, Preview doors open) |
| `TRINO_EDITOR_PHYSICS_CELLS=0b011` | The cells whose physics is loaded (issue #115; Play ▸ Physics cells): the Scene view grays the other cells' colliders and labels each cell with its physics |
| `TRINO_EDITOR_PHYSICS=sim` | Play here walks the `player` on the engine's `CharacterController` (Play ▸ Simulate controller) and the Game view draws its debug overlay: body, ground normal, step probe, status line |
| `TRINO_EDITOR_LANG=<tag>` | the editor-wide preview language (issue #59): the Localization tab's, the UI tab's (unless `TRINO_EDITOR_UI` names one) and Play's `TRINO_LANG` |
| `TRINO_EDITOR_ACCESS=cvd=deuteranopia,text=200,contrast=on` | the Accessibility tab's simulation at start: the Scene, Game and UI views through that color vision, the UI tab at that text size and contrast (`AccessSettings::parse_text` keys) |
| `TRINO_EDITOR_UI=<screen>[,n64\|3ds\|pc\|4k\|wide\|web[,<lang>\|default[,<node id>]]]` | open the UI tab on `ui/<screen>.ui.ron` for that target and language with that node selected, e.g. `TRINO_EDITOR_UI=pause,3ds,pt-BR,quit` |
| `TRINO_EDITOR_ANIM=<model>:<clip>@<time>` | the Animation tab previews that clip, paused at that time |
| `TRINO_EDITOR_ANIM_VIEW=ghosts=3,blend=wave:0.5,look=n64,palette,ik=12:0.2:force` | its view options (onion skin, crossfade, look, palette; foot IK on a slope in degrees, a step in metres under the left foot, forced on the N64 look) |
| `TRINO_EDITOR_ANIM_GRAPH=<graph>[:param=v,..]` | the Animation tab in Graph mode on `assets/anim/<graph>.anim.ron`, parameters set once it bakes |
| `TRINO_EDITOR_ANIM_SELECT=state:<name>\|transition:<i>\|layer:<name>\|mask3d[,..]` | selects a state or a transition in Graph mode; `layer:` shows a layer's machine first (issue #112: `layer:upper,state:aim`); `mask3d` picks the layer's mask in the 3D preview (issue #136) |
| `TRINO_EDITOR_OPEN=fake-object` / `array` / `material:<logical>` / `model:<logical>` / `prefab:<logical>` / `particles:<name>[@pc\|n64\|3ds]` / `audio:<sounds/x\|music/x>[@pc\|n64\|3ds\|web]` | open the fake-object or array dialog, an asset inspector (`audio:`: the waveform overlays that platform's decode), or a prefab in edit mode |
| `TRINO_EDITOR_PALETTE=<query>` | open the command palette (Ctrl+K) with that query |
| `TRINO_EDITOR_PLAY=here` | start **Play here** on the first frame: the scene runs inside the Game view (CI smoke) |
| `TRINO_EDITOR_ECHO_LOG=1` | mirror the Console to stderr (see reloads, errors, saves) |
| `TRINO_EDITOR_GAME=pc\|n64\|3ds\|web\|n64x\|3dsnew` | the Game view's profile (default n64) — screenshots of each platform's variant; `n64x` / `3dsnew` are the hardware tiers (N64 + Expansion Pak, New 3DS) |
| `TRINO_EDITOR_QUALITY=low\|medium\|high\|ultra[,dynres]` | the Game view's quality preset on the PC and Web profiles (and the Play run's `TRINO_QUALITY`); `,dynres` turns dynamic resolution on |
| `TRINO_EDITOR_WEB_CANVAS=responsive\|720\|1080` | the Game view's browser canvas on the Web profile (the picture is the canvas over the auto pixel scale) |
| `TRINO_EDITOR_SIZE=960x600` | window size (default 1600x940; never below the 960x600 minimum) — screenshot small windows |
| `TRINO_EDITOR_INSPECT=platforms\|lod\|lods\|impostor\|budget\|ao\|linear-light\|shadows\|audio\|groups` | the Inspector opens that section and scrolls to it (`audio`: the audio inspector's Platforms grid; `budget`: the scene settings' platform budget, with nothing selected; `lods`: a model's Levels of detail, and `ao`: the scene's Ambient Occlusion, or a model's baked AO, both with `TRINO_EDITOR_OPEN=model:<logical>`; `linear-light`: the scene's Linear Light; `shadows`: the scene's Shadows with each platform's line; `groups`: the scene settings' Asset groups) |
| `TRINO_EDITOR_ASSET_GROUP=<group>[@models\|sprites\|audio\|particles]` | the Assets panel opens filtered by that group's chip (on that tab) |
| `TRINO_EDITOR_TEXTURE=sprites/x\|fonts/x[@pc\|n64\|3ds\|web[,zoom]]` | open the texture inspector on that sprite or font, its preview tab on that platform at that zoom (1–8); with `TRINO_EDITOR_INSPECT=texture` its formats scroll into view |
| `TRINO_EDITOR_AO=game\|on\|off\|mask` | the Scene view's ambient occlusion mode (as the scene sets it, forced on, off, the occlusion alone) |
| `TRINO_EDITOR_POST=game\|on\|off\|bloom` | the Scene view's post-processing mode (issue #64: as the scene sets it, forced on, off, the bloom alone); `TRINO_EDITOR_INSPECT=post` scrolls to Scene settings › Post-processing |
| `TRINO_EDITOR_VIEW=<view>[:near,far]` | a surface view in the Scene and Game views (see "Surface views"); the meters are `depth`'s range |
| `TRINO_EDITOR_SHADOWS=tier\|off\|debug` | the Scene view's shadow mode (as the tier draws them, none, debug: magenta shadows with every receiver and caster outlined) |
| `TRINO_EDITOR_RIPPLE=1` | keep a ripple ringing on the selected entity's water surface: one drops once the scene resolved, and another whenever it has faded (the inspector's "Drop a ripple"; screenshots of ripple rings) |
| `TRINO_EDITOR_LOD_PREVIEW=<m>` | preview the selected entity's LOD at that distance (both views) |
| `TRINO_EDITOR_SMOKE_FRAMES=N` | close after N frames (CI smoke test; the launcher too) |
| `TRINO_EDITOR_LAUNCHER=1` | show the project launcher even when a scene hook is set (screenshots) |
| `TRINO_EDITOR_RECENT=<file>` | the launcher's recent-projects file (tests: never the user's own) |
| `TRINO_EDITOR_UPDATE=off` | no automatic update check at start (a preference, like the two above: these three do not make a run scripted) |
| `TRINO_ENGINE=<checkout>` | the engine checkout the launcher creates projects from |

Example — look at an entity in the Game view, then read the PNG:

```
TRINO_EDITOR_TAB=game TRINO_EDITOR_SELECT=robot-walker \
TRINO_EDITOR_SCREENSHOT=/tmp/shot.png TRINO_EDITOR_SCREENSHOT_FRAME=60 cargo run -p trino-editor
```

Keys worth knowing (F1 lists all):
- Scene view navigation is Unity's (`viewport.rs` › camera controls, `gizmo::OrbitCam`):
  - Alt+LMB orbits (0.003 rad per pixel; what faces you follows the pointer).
  - MMB drag pans; so do Ctrl+Alt+LMB and a left drag with the View tool (Q).
  - Alt+RMB zooms along the drag's longer axis (right or down: in). The wheel zooms.
  - Hold RMB to fly: mouselook, WASD along the view, Q/E down/up, with a soft start,
    acceleration while held and Shift faster; the wheel sets the speed (shown in the
    view). Flying switches an orthographic view back to perspective. While flying the
    editor's shortcuts stand down (W is forward, not the Move tool).
  - The arrow keys walk; F frames the selection and makes it the orbit pivot.
  - Q / W / E / R: View, Move, Rotate, Scale. A left drag on empty space box-selects
    (entities whose origin shows inside the box; Shift or Ctrl adds).
  - Dropping an asset in an orthographic view: the ground hit is used only near
    the target, else the plane through the target facing the camera
    (`gizmo::drop_point`). A ray times a constant would land kilometres back.
  - 1/3/7 (+Ctrl) give the axis views; 5 toggles orthographic.
- The **axis widget** (top right) is Blender-style:
  - Click a tip to look from that axis; click it again for the opposite side
    (`OrbitCam::snap_to_axis`, judged on the goal yaw/pitch).
  - Drag anywhere on it to orbit.
  - Click its centre or the Persp/Ortho label below it to switch projection.
    Looking down an axis, that axis's tips cover the centre and win the click.
- Gizmo:
  - Translate has three planar squares (`Handle::Plane(normal axis)`).
  - Rotate has an outer view ring (`Handle::ViewRing`, around the view axis).
  - While dragging, the gizmo shows the angle, the distance or the factor. With
    snapping on (the magnet, or Ctrl), it also shows the notches it snaps to.
  - X: world or local axes (the Scale tool is always local). Z: the active entity's origin or the
    selection's center. All three tools take the whole selection (top-level entities; children follow).
  - A ring's angle is measured on its plane (`drag.rs::Spin`), not on the screen.
  - Esc puts a drag back (`Tools::cancel`); one whose entities are no longer where it left them ends
    (`Tools::check`).
  - V held: from a vertex to a vertex. Ctrl + Shift held: the Move tool's middle
    (`Handle::Free`) goes over surfaces. Both are toggles too, beside the magnet.
  - Steps: `Tools::session` until saved to the project's `assets/editor.ron` (`tools/snap.rs`).
- **Shape tool** (T; ADR 0102, `tools/knobs.rs`): dots on the active entity's collider, light and props with a
  gizmo, on what an instance's overrides give its parts, and on the sun with nothing selected. Shift takes both
  sides of a box. Magnet, Ctrl, V and Ctrl + Shift work as with the Move tool. A faint dot is on a line seen end
  on and stays: turn the view. **A path's points** (ADR 0108 §6, `tools/points.rs`): drag one; Shift + click
  or drag the line adds one there; Ctrl + click a point, or Delete with the mouse on it, deletes it. The view says
  what a click would do while Shift or Ctrl is held. A path's point comes before a center at its place, and
  for Ctrl + click and Delete before any other dot near it. Another number with a dot is a `Kind` (what it is,
  `dots`, `along`, `out`, `dragged`, `value`, `text`); another form is a `volume::Form`.
- **`ui.input(|i| ..)` holds egui's lock**: a `Response` method (`drag_started_by`, `clicked`) or `ui.ctx()` inside
  it waits for the same lock and hangs (a debug build panics after 10 s: "Failed to acquire RwLock"). Ask
  before the closure. Only a UI test finds it: the tools' own tests have no `Context`.
- **A test drags at least some 10 pixels**: below egui's threshold a press and a move are a click and no
  drag starts. Look at where the points are on the screen before looking for the fault in the tool.
- **A key the view takes for itself** (Delete over a path's point) comes again while it is held: take its
  repeats and a second tap too (`Viewport::{deleting, deleted_at}`), or `App::shortcuts` gets the next one and
  deletes the entity. In a test, `Event::Key` pressed twice without a release is such a repeat. Test a new dot on
  an **ordinary entity** (a collider with no offset, a path from (0, 0, 0)): a fixture that keeps the dots apart
  does not see which one is taken.
- **A new handle** uses `tools/handle.rs` (`PointDrag`: a point
  held along a line or on a plane, `over_dot`, `draw_dot`) and `tools/snap.rs` (`Snap::position`,
  `length`, `angle`), and returns its edit as a `ViewAction`: `App` makes one undo step of what
  changed between two settled frames. Take where the drag began at its start, and compute each frame
  from there: adding up the frames drifts and loses the bits of what is put back.
- **Test a handle in the six views along an axis too**, parallel and in perspective
  (`tools/tests.rs::axis_views`): there two ends of a shape lie over its center, a line is a point, and from
  2 km away the sums leave digits. Three slanted views passed while no offset could be grabbed in the front view.
- **A key can come in the middle of a drag**: `Viewport` asks `Tools::busy` for the tool of the drag, not
  `Viewport::gizmo`, until the button is up.
- **Test a drag by the point it holds**: project the point after the edit and ask that it is under the
  mouse, from both sides, with the entity away from the middle of the view. A test of how far the rings
  turned passed while they turned against the mouse (the world is left-handed); one with the entity in
  the middle passed while some turned against it at the sides (perspective: what faces the eye is judged
  from the eye to the point, never by `Proj::forward`).
- **A drag holds paths, and a path is a place in a list**: check each frame that the entities are still
  the ones taken, under parents that are where they were, before writing to them.
- **A view does not see every release.** The button can go up behind another tab or in another window, and
  `primary_released()` is true too in the frame where a click on the tab's header brings the view back.
  What a view keeps while a button is down ends when the view was not drawn in the frame before
  (`Viewport::drawn`, `cumulative_frame_nr`). egui keeps its own drag over a lost focus and then finds no
  new one in the next press: `App` lets go of everything there (`app.rs::let_go_without_focus`: `stop_dragging`,
  the item of a drag and drop, which egui keeps apart, and a new `PointerState`). It runs **before any widget**:
  `drag_stopped()` is true only until the end of the frame that sets it, and a widget that writes its file on it
  would lose the edit.
- **Turning an entity in code**: `tools/turn.rs`, in 64 bits, then `Transform::set_rot`, from
  `Transform::angles()` (put them in `rot` first: `set_rot` does nothing when `rot` already says the
  new angles, whatever `quat` draws). The core's
  `Vec3::normalized` uses the consoles' fast square root (two Newton steps: its unit vectors are off by up to 5e-6): a
  direction the tools go by takes `turn::unit`.
- Ctrl+K: the command palette, with every menu action searchable.
- Ctrl+Shift+P / Esc: start / stop Play here (it has room for 130 entities, and says how many it leaves out).
  F9: pause or go on; F10: one step (Play here, or a game that takes them).
- Ctrl/Shift+click in the Scene view: multi-select; in the Hierarchy Shift+click is a range. Shift+C: the
  children. Esc or Shift+D: deselect (the Inspector shows the scene's settings).
- **Hierarchy** (`panels/hierarchy.rs`, ADR 0110): a row's upper and lower quarter are the edge between two
  rows, its middle the row. `Outline::edge` says which place an edge and a level are (its test puts a row at
  every one and looks where it comes out). A drag carries a `RowDrag { row, paths }`: a field that takes one
  entity reads `row` (`theme::dropped::<RowDrag>`). A `Line` with a `part` is a row that is no entity of the
  document. The search is `trino_scene::search`: a new component does not compile until `has:` has a name for it.
- **Copies** go through `trino_scene::clip`: `Clip::{of, paste}`, `Scene::duplicate`. It is the one place that
  rewrites the references of a copy; a new type of reference goes in `PropValue::each_ref_mut`. Portals name
  cells by the end of a path, not as references do: `Room::all` lists the cells as the resolver finds them.
- **Renames and moves take the references along** (ADR 0112): `trino_scene::follow::plan` is asked
  *before* the edit and `follow.rs` writes it in the same undo step. A new way to give an entity another
  name or place goes through `App::rename` or calls `App::follow` first; a new type of reference goes in
  `PropValue::each_ref_mut` and `follow::own_refs{,_mut}`, in one order. The Inspector's name field
  writes each letter and follows once, when the typing ends (`App::naming`); what reads the document's
  files or a prefab's again calls `App::end_typing` first (the Inspector's name, the Hierarchy's
  rename and the keyboard), since both are of a path.
- **A file changed from outside over unsaved edits**, or to a text that cannot be read, is refused
  (`Doc::outside`) and said. Once those edits are undone they no longer explain a save (`Doc::let_go`):
  `Doc::save` refuses the first one after, and the next one replaces the file. A write that fails and leaves the
  file as it was changes nothing of this; one that leaves it half written makes it the editor's to write again.
  A save that ends in the middle leaves what it wrote in `Doc::half`. `Doc::save` is the only way from a document to its
  file, and `App::save_open` the only caller in the app. It asks what the save is for: one on the way to
  something else (`Saving::OnTheWay`: Play, back from a prefab) never replaces a refused text, and what it was
  on the way to does not happen; Play asks `Doc::may_write` with nothing to save too. The text of a prefab's
  file is read with `prefab_text`, to open it as to write over it: the library keeps the last good one.
- **GameObject › Arrange**: align, distribute, array, drop to surface.
- Dropping a `.glb`, `.gltf` or `.png` on the window imports it and writes the
  manifest entry.
- A material dragged from Assets goes on the surface under the pointer (`dress.rs`, ADR 0106): the
  submesh hit, or the whole model with Alt; on a prefab's part, as this instance's override. Also on
  a row of the Hierarchy and on the Inspector's material fields. `dress::check` is why one takes none
  (a variant or a prefab's list decides there, two parts with one name): a toast says it. A new rule of
  what a view draws (a cull, a LOD level, a side) goes in `Viewport::sight` or `dress::Drawn`, which the
  pointer reads too; `the_scene_view_takes_a_material_where_it_shows_one` compares it with the picture.
  What is asked every frame of a drag tests a bound first: `ModelAsset::posed_sphere` for a model with joints
  (it wants `Mesh::pose_world`; `pose` has the inverse bind in it, and gives a sphere that misses).
- With several selected the Inspector edits them all (`multi/`, ADR 0109): ≠ at a label and a dash for what
  they differ in, a bar for what is not the default, and a click on the label for "Reset to default" and "Give
  all the value shown". An edit is what changed, never the new value whole: a new leaf type goes in
  `multi/fields.rs`, a button that is no edit of a value asks `marks.each(|e| ..)`, and a widget that takes a number
  says `several::wrote()` (chosen: everybody's) or `several::moved(..)` (dragged or stepped: by as much).
  `Doc::sel` (`selection.rs`) is set whole, so a command that selects something leaves nobody beside it.
  An entity's row dragged from the Hierarchy, or a tile from Assets, goes on a reference.
  In a test the marked label is a button named "Reach: Mixed light.radius" or "speed: Changed Prop speed" (ask
  for the end with `contains`: an exact name that is not there passes any `is_none()`), an element of a
  list is moved by "Element 2 of waits", and the buttons after a component are "Copy the values of light",
  "Paste values on light", "Reset light to its defaults" and "Remove light".
- Three traps with egui's lists. `ComboBox::truncate()` cuts at the end of the row, not at `width()`: before a
  button, put it in a `ui.scope` with `set_max_width`. A menu closes by itself for the mouse only: call
  `ui.close()` for the keyboard. In a test, a drag after `scroll_to_me()` needs the panel at rest, or it
  takes nothing and "nothing moved" passes: wait for the rectangle to stay, and end with a drag that works.
- A paste asked for by a button waits three frames for the system's text (`App::pasting`): in a test, send
  `Event::Paste` within two steps of the click, or it says that the clipboard is empty.
- Assets has a folder tree that follows the logical paths; a folder picked limits the grid and the search.
- Two traps with egui's drags. While something is dragged, `hovered()` is false and `hover_pos()` is
  `None`: read `ui.input(|i| i.pointer.interact_pos())` and `contains_pointer()`. And
  `dnd_release_payload::<T>()` throws a payload of another type away: use `theme::dropped::<T>()`.
- What draws an item in a view is `DrawItem::draw_with` (submesh materials, liquid, outline), never
  `draw_model_matrix` with its params.

The Game view shows a **budget HUD** (tris, sprites, texture bytes vs the console's
`Caps`; under the N64 profile also **N64 3D time** — this frame's T&L work through the
calibrated cost model `trino_core::perf::N64_COST`, against one 30 fps frame) and culls interior cells like the game does.
Below it, the **platform budget** of the scene camera (`trino_scene::budget`, the same
numbers as `cargo xtask scene budget`): the N64 frame as the slower of CPU and RSP, how
many draws take the RSP and the most common reason the rest don't, the 3DS triangles,
and draws sent but unseen. The "N64 3D time" row then uses that CPU/RSP split, so the
HUD's two N64 figures agree. The Inspector's scene settings (nothing selected) list every
reason (`off the RSP: n × reason`, `off the 3DS GPU`, `off the PC GPU`) as a collapsed
header that opens on the entities it holds back (frameless buttons; clicking one selects
it), and each unseen draw. Clicking the HUD's platform lines selects nothing and scrolls the
Inspector there (`ViewAction::OpenBudget`, `App::scroll_to_budget`). A selected model's
**Render path** row shows PC / N64 / 3DS as GPU, RSP or CPU (the rule on hover and in the
line below), from `FrameBudget::paths` matched by `Scene::draw_name`. The
budgets are cached on the scene text, the library revision and the project generation
(`App::budgets`), and hidden during Play here (the camera is the game's then). They use the
PC bakes except where a console has its own source (`assets/n64/...`) or does not bake a
model (`platforms = [..]`): `App::console_models` bakes those, as `scene budget` does.

The Scene view draws collider, cell and portal wireframes.

**Lights** (ADR 0088): GameObject › Light, or Add component › Light. The selected one draws its reach
(three circles, or the cone and the ring of its full strength: `viewport::light_lines`); both views are
lit by the ones their platform picks from their camera, without fades, so a still view is the same
picture however it got there. The HUD says `lights: 2 of 20 ..., 18 in view stay dark`.

**Effects and cameras** (ADR 0107, `carried.rs`): Create › Particle effect or Camera, Add component, or an
effect dragged from Assets. `Effects` plays the scene's in both views (`App::effects`, with
`App::animate`), asks for a frame only while one plays or has particles in the air
(`EffectPlayback::is_idle`), and draws through `Placed`, which puts the billboards where the
near-orthographic view has the world: anything else drawn with a `RenderCam` needs its `scale` too. Play
here has its own beside the game (`play.rs::Effects`), drawn through `ShowcaseGame::render_with`.
`Through` is the Scene view looking through a camera (`CameraAt`: an entity, and which of its own it is, for
an instance with several): it puts `Viewport::cam` beside it each frame and is over when the cam's goal is
another one, so new navigation needs nothing for it. The view's own cam waits in it: whatever stores or
replaces `scene_view.cam` calls `look_through(None)` first. The selected camera's picture is
`Viewport::draw_picture`, a render target: what every shot of the scene draws goes in `draw_shot`, or the
picture lacks it.

**A path kept from frame to frame** is another entity's after an edit before it. `Doc::follow(path)` has
`Doc::sync` carry one through every edit, whatever made it (`changes::carry`, by what the entity is), and
`Doc::followed()` is where it is now, `None` when it is gone or not to be told from another: say so then
(`Through::keep` gives the reason), never go on with the old path. It is sure of one edit, not of several
taken as one: `run_cmds` syncs before each command. There is one path, the camera looked through; for
more, make it a list.

**Props** (ADR 0092): Inspector › Props appears for a project with `assets/props.schema.ron`
(`panels/props.rs`; the gizmos are `tools/prop_gizmo.rs`, drawn by `viewport::props`). A prefab instance's parts have a **More**
fold with their own position, props, shadow and collider. A new widget over file data uses
`theme::drag`/`theme::slider` and a test that selects an entity with a wrong value and finds the
document unchanged, shown and after a Tab through its number boxes (`egui::DragValue` and
`egui::Slider` are not used directly: they store a value again when the focus leaves; `view_slider` is
for the editor's own state). **Saving** (`Doc::to_text`) edits the text on disk in place
(`Scene::to_ron_over`): only what changed, comments moving with their entity. A new way to write a scene or
a prefab file goes through it too (`App::save_prefab_file`), and says what it lost (`warn_lost`).

Live-edit check: start the editor with `TRINO_EDITOR_ECHO_LOG=1` in the background, edit a
`.material.ron` / `.prefab.ron` / scene, and watch for `… updated` / `… reloaded` lines.

### Real input without a desktop

The hooks and kittest never press a key the way a person does. For that, run the
editor in a compositor nobody sees and feed it a real pointer and keyboard:

```sh
# a headless Wayland session (its own XDG_RUNTIME_DIR), a VNC server into it
export XDG_RUNTIME_DIR=$scratch/run WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1
sway -c sway.conf &            # output HEADLESS-1 resolution 1600x940; xwayland disable
WAYLAND_DISPLAY=wayland-1 wayvnc --unix-socket $XDG_RUNTIME_DIR/vnc.sock &
WAYLAND_DISPLAY=wayland-1 ALSA_CONFIG_PATH=null.conf trino-editor <project copy> &
WAYLAND_DISPLAY=wayland-1 grim shot.png        # what it shows
```

- Input goes in over the VNC socket (an RFB client: absolute pointer, button down/up,
  key down/up). Keep **one connection open** for the whole session: the first key of
  each new connection was lost, which looked like "Esc does nothing".
- Start the editor **without** `TRINO_EDITOR_*` hooks (only the preferences
  `TRINO_EDITOR_RECENT`, `_UPDATE`, `_LAUNCHER`): a hook makes the run scripted, and a
  scripted run never asks about unsaved edits, restores a scene or checks updates.
- `swaymsg` closes a window politely (`kill`), and moves a game's fullscreen window
  out of the way (`[title="..."] fullscreen disable, resize set 640 376`).
- Work on a copy of the project (`cp -a --reflink=auto`), with a null ALSA device.
- **One input client per session.** A second one left over from an earlier session
  takes every other command: sequences arrive in pieces (letters of a typed name land
  outside the field and switch tools) and every picture looks one step behind. A
  `setsid ... &` gives the wrapper's pid, not the client's: start it without `setsid`
  and keep `$!`.
- **Measure the CPU too**: `awk '{print $14+$15}' /proc/<pid>/stat` twice, five
  seconds apart (100 ticks a second per core), with the window shown and on another
  workspace (`swaymsg workspace 2`). That is how the event loop's spin was found.
- **X11 in the same session:** `Xwayland :77 -geometry 1600x940 -noreset` as a client
  of the headless sway, then the editor with `DISPLAY=:77` and no `WAYLAND_DISPLAY`
  (CI's smoke runs are X11, under `xvfb-run`).
- **Stop what you started by its PID, never by name.** `pkill -x Xwayland`, meant for
  the test X server, also ended the desktop's own: every X11 application of the
  person's session died with it, the tool this agent ran in included (twice,
  2026-12-14). Keep `$!` of each process and unset `DISPLAY` in the session. Better,
  run the session in its own cgroup (`systemd-run --user --scope --slice=<name>.slice
  -- <cmd>`) and end only PIDs whose `/proc/<pid>/cgroup` names that slice; on a
  machine somebody is working on, the slice also takes `CPUQuota=` and `MemoryMax=`
  (`systemctl --user set-property --runtime <name>.slice ...`).
- Never name a shell helper after a command it calls (`tr() { ... tr ...; }` forks
  without end). To look for a process, match its exact name (`pgrep -x`), not a
  pattern your own command line contains.

## What's where (crates/editor/src)

| File | Role |
|---|---|
| `main.rs` | start rule (`start`: launcher, project argument or the old hooks), `Shell` (launcher, then editor) |
| `pacing.rs` | the event loop's wait: eframe's handler wrapped so a redraw is awaited in short waits, not a spin (`Pace`, `Paced`) |
| `launcher.rs` | the project launcher: recent projects, open existing (validated), create from a template |
| `recent.rs` | the recent-projects file (location, parse, save, ages) |
| `scenes.rs` | which scene a project opens, the scene list (subfolders too), path normalization, the last-scene memory, the Open Scene filter |
| `unity.rs` | Help › Coming from Unity: the cheat sheet's rows (kept equal to `docs/unity/README.md` by a test) |
| `update.rs` | the updater's state and window over `trino-install` (Help menu, launcher) |
| `app.rs` | state, `Cmd` queue (panels never mutate structure directly), menus, toolbar, status bar, file sync, shortcuts, undo commit |
| `doc.rs` | the document (scene or prefab being edited) + undo/redo (auto-coalescing; a step holds what differs) |
| `changes.rs`, `kept.rs`, `index.rs`, `overlay.rs`, `later.rs` | what keeps a large scene fast: noted writes and patches, the resolved scene kept between frames, lookups, the marks as a picture, work on a thread (see "Large scenes") |
| `viewport.rs` | Scene/Game views through the real `PcRenderer`, overlays, drag-and-drop |
| `viewport/picking.rs` | what a click takes: the index's boxes choose, the triangles decide, a click again goes behind. The paths kept between frames (`Taken`) are moved by `Cmd`'s own path translation as instances open and close (`Parts::each_other_path`): a new one has to be registered there. The pointer's thing is kept while what found it is the same (`HoverKey`) |
| `viewport/surface_view.rs` | the surface views' menu, button, legend and the value under the pointer |
| `material_preview.rs` | a material on four shapes at its real size, in the Inspector or a window of its own |
| `ui_tests_surface.rs` | the surface views and the material preview driven through the UI |
| `viewport/choice.rs` | the Scene view's switches (level lights, pins), kept in `target/editor/view.txt` of the project (a person's start only) |
| `gizmo.rs` | orbit camera (fly, dolly, axis snaps, near-orthographic `RenderCam`), projection (same math as `tessellate`), rays, the axis widget |
| `tools/` | the transform tools (ADR 0101; the table is in `tools/mod.rs`): `snap.rs` steps and grid, `handle.rs` a draggable point, `turn.rs` rotations, `group.rs` a selection as one body, `gizmo.rs` + `drag.rs` the handles, `knobs.rs` + `volume.rs` + `prop_gizmo.rs` the Shape tool (ADR 0102), `points.rs` a path (ADR 0108), `targets.rs` vertices and surfaces, `wire.rs` the wireframe, `ui.rs` the toggles |
| `panels/{hierarchy,inspector,assets}.rs` | the panels |
| `pictures.rs` | which pictures of assets a frame showed, and how many of each it makes (ADR 0111) |
| `large_project.rs`, `ui_tests_assets.rs` | a generated project of thousands of assets and its measure; the Assets tab's budgets and flows |
| `dialogs.rs` | fake object (live preview), new material/scene, make prefab, export |
| `project.rs` | asset catalog, thumbnails, fake-object/manifest file operations |
| `theme.rs` | palette, fonts (Inter, JetBrains Mono, Phosphor icons), shared widgets |
| `play.rs` | Play here: the scene as a game inside the Game view (keys → `InputState`), its effects beside it |
| `play_game.rs` | what the Play button runs and where the game starts, the link with a running game (Pause, Step) |
| `after_save.rs` | `[editor] after_save`: the project's command after a save, and the person's Allow |
| `carried.rs` | the scene's effects in the views, the view through a camera, the selected camera's picture and lines |
| `parts.rs` | the parts of a prefab instance as entities: their paths, the instance opened around a panel or a command, whose a part is (see "Parts of a prefab instance") |
| `panels/overrides.rs` | Inspector › Overrides: what an instance changes, part by part, with Apply and Revert |
| `ui_tests_overrides.rs` | parts edited in place, the list, variants, Replace with prefab |
| `dress.rs` | what a dropped material is written on (`Target`: an entity or a prefab's part, a submesh or all), why it takes none (`check`) and the ray against a mesh's triangles as drawn, pure, unit-tested |
| `ops.rs` | arrange operations (align, distribute, array, drop to surface, group delete) — pure, unit-tested |
| `palette.rs` | command-palette matcher (the app builds the item list from its menus) |
| `budget.rs` | Game-view budget HUD rows from `FrameStats` vs `Caps` |
| `anim_panel.rs` | the Animation tab: its own preview renderer, clips, transport, crossfade, measurements (`trino_asset_pipeline::anim`), onion skin, palette, looks, console pose export |
| `anim_graph_panel.rs` | Graph mode: the canvas of one machine at a time (`GraphEdit::layer`: 0 the base, `k` layer `k-1`; `states_in`/`transitions_in` pick its vectors), parameters, the layer list with mode, weight and the mask (`mask_view`: the rest skeleton from the front, click a joint; or the per-joint boxes), the 2D blend space (`blend_2d`: drag points, click or drag the value), the transition mode, the fold notes of the previewed look; the preview pushes `GraphEdit::layered_pose` into its renderer (the look's tier folds it) |
| `panels/particles.rs` | Assets › Particles inspector: fields, caps per platform, the live preview (`ParticlesView`) with Burst |
| `preview.rs` | a small offscreen preview with its own `PcRenderer` (Animation tab, particle inspector) |
| `multi/` | an edit of the active entity written to every one selected: `fields.rs` (write and compare, by field), `blocks.rs` (blocks of props by kind and nth), `clip.rs` (values on the clipboard), `mod.rs` (`Edit`, `Mixed`, `Watch`, `Form`, defaults) |
| `selection.rs` | the active entity and the ones selected with it, one value set whole, with a number that says it changed |
| `panels/marks.rs`, `panels/pickers.rs` | the label of a row (mixed, not the default, its menu) and what comes after a component; the searchable field of every reference and the handles of a list |
| `panels/lod.rs` | Inspector › Model › LOD: the chain (mesh / impostor / cull), per-platform starts, cost per level, the preview slider |
| `panels/levels.rs` | Model asset › Levels of detail (`lods` in the manifest, ADR 0132): count, errors, lock, what each level came out as; the made levels beside an entity's chain in `panels/lod.rs` |
| `panels/impostor.rs` | Model asset › Impostor: settings, Bake (the same `impostor::bake` as the CLI), atlas preview, fresh/stale badge |
| `panels/platforms.rs` | Inspector › Platforms: per-platform variants (grid of PC/N64/3DS columns, stacked when narrow) |
| `layout_audit.rs` | test helper: no widget off the window, none overlapping (accesskit rects); `assert_clean` first `settle`s (frames until two in a row lay out the same, ≤ 20) and leaves floating layers (toasts, tooltips: `Order::Tooltip` and up) out of the overlap check (GitHub #72) |
| `ui_tests.rs` | headless UI flows with egui_kittest (real `App` + wgpu): drive panels by accessibility label |
| `ui_tests_shell.rs` | the shell's flows: scenes in tabs, Save As, Revert, the leave question, the menus, box select and the View tool; `unity_guide_media` records the Unity guide's pictures and clips |
| `ui_tests_multi.rs` | several entities in the Inspector, references searched and dropped, lists, defaults, values copied |
| `ui_tests_large.rs`, `large_scene.rs` | scenes of thousands of entities: the work of a frame counted, and the times (`TRINO_LARGE=500,2000,10000`, release) |
| `ui_tests_play.rs` | playing the project's game: the menu, Pause and Step, the command after a save, a template built and played for real |
| `ui_tests_anim.rs`, `ui_tests_inspector.rs` | the Animation tab's and the Inspector's regression flows |
| `widget_tests.rs` | widget tests with egui_kittest and no renderer (no GPU, not ignored): inspector editors, Console |
| `audio.rs` | audio measuring on a worker (`audio::encode`, like the bake), per-platform totals for the budgets, the preview player (an offline-capable `PcAudio`), the Mixer's `MixState` |
| `panels/audio.rs` | Assets › Audio inspector: waveform + codec noise, Play per platform, bake settings, the Platforms grid; the budget lines; `name_slider` |
| `panels/mixer.rs` | the Mixer tab: bus volumes and preview mutes, duck rules; writes `assets/audio.toml` |
| `ui_screens.rs`, `panels/ui_screens.rs` | the UI tab (issue #58): edits `ui/*.ui.ron` live — tree (add/duplicate/delete/drag), inspector, preview through the real renderer profile per target (3DS: both screens) and language, focus-order/selection/overflow overlays, issues from `validate` + `audit`; saves when the pointer and keyboard are idle, keeping the leading comments; outside edits reload. Tests: `ui_tests.rs::ui_tab_edits_screens_and_follows_their_files` (GPU, `--ignored --test-threads=1`) |
| `profiler.rs`, `panels/profiler.rs`, `panels/profiler_reports.rs` | the Profiler tab (issues #62, #79): traces A/B from `target/traces/` through `trino-trace`, timeline, frame flame graph, zone and diff tables, live reload, the budget's measured N64 line; the Reports view (live PC frame, `target/perf/` reports) and the A/B view (see "Profiler tab") |
| `localization.rs`, `panels/localization.rs` | the Localization tab (issue #59): keys × languages from `assets/i18n/*.ron` (default first, pseudo-locales last), cells marked own / fallback (amber) / missing (red), edits written through `write_echo` (comments are not kept), add or remove keys and languages, a pseudo-locale, CSV at `assets/i18n/strings.csv`, `check()` issues with click-to-select, glyph coverage and N64 TMEM per checked font and language measured on a worker; the preview language is editor-wide (UI tab, Play's `TRINO_LANG`). Wide tables page sideways (‹ ›) so the layout audit stays clean. Tests: `ui_tests.rs::localization_tab_edits_the_tables_and_follows_their_files` (GPU, `--ignored --test-threads=1`) |

## Parts of a prefab instance (issue #334, ADR 0103 §6)

- **A part's path** is `[the instance.., parts::PARTS, i, j..]`. `Scene::get` finds nothing there, on purpose.
  `parts::split` takes it apart, `App::part(path)` says whose it is (`Whose::Prefab(target)` or `Added`) and its name.
- **A panel or a command that edits entities needs no case for a part.** `App::with_parts` around a panel and
  `App::run` around a command open the instances concerned (`Library::open_instance`), turn the paths into the
  opened scene's, and close them after. A new `Cmd` with a path in it goes in `Cmd::each_path` and, when it
  works on what is there, in `Cmd::works_on` (`parts.rs`), or it finds nothing at a part. One that no override
  can hold is refused first, by `only_in_prefab`.
- **`works_on` says which parts are opened**, so give it what the command really works on: the whole
  selection without what is under another of it (`top_level`), the active entity alone, or the paths it moves
  and, apart, where to. A destination counted with what moves took the part under it for one of its own, and
  nothing was opened (a crash in a drag). One that only asks for another command (Create Empty asks for a
  `Create`) is not in it: opened around the first, the second gets paths of the closed scene.
- **Outside of that the scene is closed**: never save, resolve or compare inside, never keep a path of the
  opened scene. A refused close drops the edit; the reason is in `App::part_refused` and in a toast, once.
- **While an instance is open a path is another entity's**: its parts are under its first child, and its own
  children come after. Items' owners are the opened paths, so what takes entities only (a box) goes through
  `App::whole`, and what keeps something by path is keyed with `App::open_instances` too (`Index::select`).
- **Put no prefab in a document without asking `no_circle`** (drop, paste of entities or of values, the
  Inspector's Source and Add component, replace, apply).
- **A prefab's file is not written over unread**: `prefab_text` before an apply and a save. What writes a
  prefab's file outside of a document's save goes through `write_echo`, which replaces the file whole
  (`replace_file`; in place where no new file can be put), as materials and most panels' text files do. Not
  `Doc::save`, particle effects, animation graphs, placeholder models or the manifest. Whatever writes a scene
  or a prefab calls `AfterSave::saved`.
- **A dialog that acts on entities chosen when it was opened** goes in `Dialog::names_entities`: it closes when
  the document changes under it.
- **An undo or a redo forgets the names of the selected parts** (`Parts::forget_names`): the step brings its
  selection. `settle_parts` does nothing while the content and the selection are the ones it saw.
- **An idle frame with a part selected opens nothing** (`Parts::unpacked` counts; `a_selected_part_changes_nothing_by_itself`).
- **What an instance can not change** is greyed by `theme::lock` with a reason: a new Inspector section of
  something an `Override` has no field for goes in `inspector::NOT_OF_A_PART`.
- **An apply is one undo step over two documents**: `Doc::commit_with(Beside)` keeps the prefab file's text before
  and after; `App::turn_prefab` writes it back, but not over a text that is neither.
- **A variant** is `DocKind::Prefab { variant: true }`: its scene holds one instance of its base. `Doc::root()` is
  the root of its parts, `Doc::refs()` how its references are written, `Doc::prefab_in()` what is saved. Ask
  `is_root(path)`, never `path == [0]`.
- In tests: an instance starts folded (`app.expanded.insert(path)`), a row's label says what it is (`"cap, a part"`,
  `"cap, a part changed here"`, `"x, added here"`, `"x, removed here"`), and the second click on an instance in the
  view takes the part.

## Large scenes (issue #329, ADR 0099)

A frame does the work of what is in sight and of what was edited, not of the scene. To keep it so:

- **Write through the narrowest door.** `doc.scene.own(path)` for one entity but for its children (what a
  panel asks for on every frame: a level is often one entity that holds the rest), `get_mut(path)` for one
  with them, `environment_mut()`, `requires_mut()`; anything else that writes to `doc.scene` counts as an
  edit of everything (right, and slow). `app.lib` gets a new revision on every write: a panel edits a copy
  and puts it back when it changed, or every frame would be an edit of the library.
- **What is made from the scene is kept by its content**: `App::content()`, (document, library, baked
  assets). A view is given the content of what it shows (`ViewInput::content`).
- **No walk over `resolved.items` or the entities on every frame**: `resolved.under(path)` is an
  entity's items, `Index` has the kinds, the origins and the picking. What a panel shows of the whole
  scene (the cells' names, who has a material) is in `App::census()`, made again when the tree changes and
  not when an entity moves (`Doc::tree_rev`); the Hierarchy's rows are kept the same way (`Outline`). A
  list as long as the scene goes through `theme::rows`. (Drawing a view again does go through the items.)
  What needs whole resolves goes to a thread (`later::Later`), and a thread that needs the scene on every
  edit keeps its own and is sent `changes::copied` (`autosave.rs`).
  What a job reads is taken on the UI thread, in the frame that finds the scene still: take the library
  with `lib.shared()`, never a copy. Four jobs copied it whole, and the street's prefabs brought such a
  frame of a drag to 6.85 MB where the limit is 6 (`a_thread_is_given_the_library_not_a_copy_of_it`).
- **A new field of an item** does not compile until `DrawItem::gives_way` says whether something outside
  the item is made from it.
- `ui_tests_large.rs` fails when a frame of ten thousand entities does more: it counts what walks go
  through and what is compared (`Scene::walk` and an entity's `==` count themselves; a loop of your own says
  `trino_scene::tally::visit()`), and bounds the time of the rest, loosely. Every other UI test compares
  what is kept with what is made anew, on every frame.

## A level in several files (issue #337, ADR 0105, `level_files.rs`)

- A scene with `parts` opens as **one document**: `Doc::scene` has every file's roots, `Entity::part` says whose
  each is (0 the level's own, `i` its part `i - 1`). What each part's file says besides its entities, and why a part is
  out of the level, is a `Parts` that goes with every undo step; what the disk has (`Files`) does not.
- What makes a root sets `entity.part = doc.active_part()`; what moves one between files is `Doc::move_to_part` (`Cmd::MoveToFile`) or `Cmd::MoveInFile`, which puts
  it at a place among the roots. Both open instances for the parts they are given (`Cmd::works_on`).
  A child's own `part` says nothing: ask `Doc::whose(path)`.
- `Doc::save` writes the files whose text changed (`level_files::changed`, which the kept copies use too) and
  returns them; pass them to `App::note_written`, or the watcher reads them back as somebody else's.
- `Doc::saved` is what the disk has as far as it is known, so `dirty()` is true after an outside change too. A save
  **refuses** (`Err`, nothing written) over a text that was never shown here, once, and over a broken file always. After
  a save that worked, `Doc::never_saved` says what is still not in it.
- A file that changed outside: write it, then `Doc::outside(file)`, which reads it and says what it did. A test that
  makes one up without writing it gets a refused save. Ask `Doc::holds(file)`, never `doc.path == file`.
- `Doc::unsaved` works out the text of every file: never each frame (`dirty()` is the cheap one).
- **Put away** is of the document and not of the scene: `resolved` leaves those parts out, so what reads it needs
  nothing; what walks `doc.scene` and shows or selects asks `Doc::is_away`. It changes `Doc::rev` with no edit. It hides
  and does not unload: the part is in memory, is saved, and `App::away` keeps its problems.
- The last check names a problem by the part's file and its index there: `Doc::root_of`.

## Paint brush (issue #372, ADR 0128, `tools/brush.rs`)

- **B** in the Scene view (or View › Paint brush, or the toolbar's brush when it has room); Q/W/E/R/T leave it. Select
  the instances first (a Hierarchy click, a box select before taking the brush), then drag
  on one: every selected instance is painted at once.
- The panel (lower left): Paint, Erase, Smooth; dirt, occlusion, wet, entry; value, size
  (world units), strength, falloff, Through (hidden sides), Fill. A pen's pressure scales
  the strength. Esc puts the stroke back.
- One stroke is one undo step: the `.tpnt` files and, for an entity without one, its
  `paint:` line (`doc::Beside::Paint`). The editor follows `paint/<scene>/` once a scene
  names it, so `cargo xtask paint fill` from outside shows live.
- A file written since the press is never written over; a scene that changes under the
  brush drops the stroke; Don't Save and Revert put back the files written since the last
  save (`App::unsaved_paint`).
- A `.tpnt` that can't be written stays in `Doc::unwritten` (the document is unsaved); a
  save writes the scene all the same, names the instance only once its file is on disk, and
  tries the stroke again. It is found by entity name once the list moved; a renamed or
  deleted entity keeps it until the name is back or the scene is reverted.
- The press loads the instances on a thread (`Brush::load`); the pointer's way is kept and
  painted over when they arrive. A UI test waits on `brush.loaded()` or on the files.
- While a stroke goes on the view draws the brush's own mask (`Brush::mask`), over the
  products'. A painted draw is on the CPU T&L, but a palette model's takes the mask as its
  surfaces on both paths.
- A prefab document has no brush.
- Tests: `ui_tests_paint.rs` (ignored, run alone).

## Kit tab (issue #370, ADR 0126, `kit.rs`, `panels/kit.rs`)

Window › Kit (there only when the project has `kits/`), or `TRINO_EDITOR_TAB=kit`. It opens
beside the Inspector. Pick a part, then click in the Scene view: it snaps into the nearest free
socket it may join, else onto the kit's grid. `[` and `]` turn it, `B` takes the next variant,
`N` makes the selected parts of the same kind the picked one (overrides kept), Esc stops.
Arrange › Loosen gives the selection a seeded turn, offset and scale. Each place or replace is
one undo step and writes the entity's `kit` field. The kit file, its checks and runs along a
path: `scene-authoring`, kits.

## Surface views (issue #362, ADR 0119)

When a picture looks wrong, look at what the surface is made of before changing it. The same views
are in a game, on the command line and here:

| View | Look at it when |
|---|---|
| `base` | a color is off: is it the texture and the tint, or the light? |
| `normals` | light falls the wrong way, a seam shows, relief is missing |
| `depth` | things fight for the same depth, or fog and occlusion start at the wrong place |
| `gloss`, `metal` | highlights are missing or where they should not be |
| `occlusion` | corners are too dark or not dark at all (1 everywhere unless the scene asks for occlusion) |
| `masks` | a layer is in the wrong place, or vertex colors were not exported |
| `lod` | a level switches too early, or the impostor never comes |
| `batches` | there are too many draw calls: one color is one call |
| `overdraw` | the GPU is the slow part (the `profiling` skill) |
| `wire` | triangles are wasted, or too few for a curve |
| `steps` | a parallax (ADR 0122) costs more than you expect: where its march runs, and how far |
| `density` | a surface looks blurry or noisy beside its neighbours: texels per meter against `[art]` |

- **In a game's window on the PC:** `TRINO_VIEW=normals`, `TRINO_VIEW=depth:0,20`, with `TRINO_SIM=native`
  for `apps/pc`, which starts in the N64's look. A headless run doesn't read it. In a page: `?view=depth:0,20`.
- **With no display, as numbers:** `cargo xtask scene shot scenes/x.scene.ron --view depth --probe
  320,180 --json` gives `value` and `text` for each `--probe`, and the legend. Ask for the number
  instead of guessing it from the picture.
- **Here:** View › Surface view (the Scene view's), View › Surface view in the Game view, or the
  button in either view's toolbar. The legend says the value under the pointer.
- A console's look has `base`, `masks`, `lod` and `wire`; for another the legend says "not in this
  look" and the lit picture stays. The wireframe and colliders looks draw no surface view: picking one
  goes back to the shaded look.
- The Scene view's near-orthographic camera is far off over a small world (`RenderCam`): `Space` in
  `surface_view.rs` turns depths back to meters. Anything else read from the picture there needs it.
- What changes the picture of a view goes in `Viewport::surface_rendered`, or a still view keeps the old
  one.

**A material at its real size:** select it in Assets; "At its real size" is under the thumbnail. Plane,
cylinder, sphere and outside corner, unwrapped in meters, beside a figure of 1.8 m and a rule of two
meters. Judge a texture's scale there, against the rule's bands of 10 cm. "Texture repeat" is the
preview's own and is not written to the material.

## Water (ADR 0015)

- The material inspector's **Water surface** section (`inspector::water_editor`): a
  checkbox, then flow, detail flow, swell height and frequency, ripple response.
  **Drop a ripple** (`Cmd::DropRipple`) starts one on the selected surface. The Scene
  and Game views run `set_water` with the editor's clock and ripples
  (`App::water_time`, `ripples`), on every profile.
- The budget's water lines (`trino_scene::budget::water_lines`): per surface,
  triangles, combiner cycles, and the N64 TMEM of its layers (`Project::tmem`).
- **Drop a ripple** lands on the surface's triangle nearest the scene camera's target
  (`app::ripple_point`). The middle of a curved river's bounds is on the bank, where
  the ring never showed.
- **The Scene view measures fog as if the orbit eye were at most `DEFAULT_DIST` away**
  (`viewport::scene_view_fog`): framing the 30 m river put the eye 45 m back, past
  the showcase's fog end, and the whole view turned the fog's color. The Game view
  keeps the real fog.
- Hook: `TRINO_EDITOR_RIPPLE=1` keeps a ripple ringing on the selection, for
  screenshots. A ripple lives 2.2 s and the editor's first frames are slow: take the
  shot at `TRINO_EDITOR_SCREENSHOT_FRAME=40`, not 90, or the ring has faded.

## Texture inspector (ADR 0017 §8)

- Assets › a sprite or font: `panels/texture.rs` (quality, `min_psnr`, a format combo
  per platform, the PC / N64 / 3DS grid of format, bytes, PSNR and memory share, the
  reasons, the master vs each platform's decoded preview). Every control writes the
  manifest through `manifest::edit::set_texture_format` / `set_texture_key`
  (`Cmd::SetTextureFormat`, `Cmd::SetTextureKey`), and the watcher rebakes.
- Measuring runs on worker threads (`textures.rs`): `texture::master` + `choose` +
  `report` per platform, the same calls as the bake and `texture report`, cached on
  (project generation, manifest text hash). Tests poll with `wait_for`, never a fixed
  number of `run_steps`.
- The watcher only prints a failed rebake to stderr; the inspector runs `choose`
  itself, so the panel (red) and the Console show the bake error.
- The Platform budget's texture lines (`texture_memory()`) are project-wide: a console
  loads every texture at boot.
- kittest: pick a combo item with `ui_tests::pick` (accessibility actions only, then
  `Popup::close_all`). Opening the combo with the pointer helper `click` is flaky in a
  panel whose rows a worker re-lays out (the texture columns being measured): the click
  lands beside the moved combo and the list never opens (1 run in 3 in CI and locally,
  2026-10-30). Budget line queries need exact prefixes (`"3DS {tris} tris"`), since the
  texture line also starts with "3DS".

## Surface palettes (issue #367)

- Assets › Materials › surfaces: `panels/palette.rs` edits every field of the file: each
  surface's name, textures (picker, or a sprite dragged from Assets), tint group, `uv_scale`,
  `gloss`, `untile`, `project`; surfaces and tint groups added and removed; the palette's
  numbers, dirt and color format. Pictures are decoded from the baked layers, and a ball shows
  every surface (`Thumbnailer::palette`).
  - `surface_palette.rs` owns the file: an edit is written once the interaction settles
    (`flush_pending`), over the file's own text (`PaletteDef::to_ron_over`, comments kept, a
    lost one is warned), never over text it has not read, and not while the file's validation
    refuses it (said beside the field). An outside edit clears the undo history.
  - The file is read when the palette is opened and when the text watcher reports it
    (`file_changed`, before the echo skip), never per frame. A file gone or half written
    keeps the last good text, the change and the history. Undo writes the old text back,
    comments included.
  - Undo / Redo are in the panel, and Ctrl+Z / Ctrl+Y with the pointer over it; elsewhere
    they stay the scene's.
  - A tint group renamed there renames what names it in the palette, not a scene's
    `palette_tint`: `scene check` names those.
  - `palette_only` sprites are not in the Assets panel: pick them in the field.
  - Tests: `ui_tests_palette.rs` (`--ignored --test-threads=1`).
- Inspector › Model › Palette tints writes `palette_tint` on the entity.
- A renderer in the editor needs the palettes uploaded (`Project::upload_palettes`): a new
  view that draws scenes goes through `upload_all` / `upload_some`.

## Hardware tiers (issue #54, ADR 0020)

- Game view picker: **+Pak** after N64 and **New** after 3DS (accessible names "N64 +
  Expansion Pak", "New 3DS"); below 560 px only the active console's tier toggle shows.
  `GameView::target()` is the console with its tier (`set_profile_tier`), and it is what
  `App::resolved_game` and Play here resolve; the renderer gets `set_hw_tier`.
- HUD on a tier: the title names it (`N64+Pak budget`), a base-vs-expanded table
  (`budget::tier_table`: RAM, CPU, frame or triangles, draws, the scales when they
  differ), the RAM line and the hardware line; `budget::platform_lines_on(.., shown)`
  reads the shown console on its tier (`N64+Pak ≈…`, `New 3DS … tris`), the other
  console on its base.
- Inspector › Platforms, LOD and particle caps: one shared **Tiers** switch row
  (`panels::platforms::tier_toggles`); a tier column sits after its console, starts from
  the console's value and writes the tier key only when edited (its reset appears then).
  A tier with its own value is always shown. Columns need 330 px + 70 px per shown tier
  (LOD 470 + 120), else they stack.
- The editor loads the PC bake only: a model named for a tier alone (`platforms =
  ["n64_expanded"]`) is counted in the budgets (`console_models` bakes it) but not drawn,
  like N64-only models.

## The Web (issue #47, ADR 0019)

- Game view › **Web**: `SimProfile::Web` (the native picture, `Caps::WEB`), a canvas
  combo (`WebCanvas`: responsive = the panel itself, 1280×720, 1920×1080) whose picture is
  what a browser renders (`sim::native_internal`). Its HUD starts with what the view just
  drew (`budget::web_measured_line`: calls, pipeline switches, VRAM), then the scene
  estimate's `Web … calls · … pipelines · … switches` and the phone warnings. HUD text is
  painted, not accessible: kittest checks the Inspector's platform budget instead.
- Web columns: Inspector › Platforms (four columns from 330 px, stacked below; the Web
  column starts from the PC's variant, an empty Web variant beside a PC one means "as
  written"), the LOD panel (`=PC` when the Web follows the PC's start), the texture
  inspector, a fourth Render path pill. Counting variants uses `PlatformVariants::own`,
  not `get` (which falls back to the PC for the Web).
- Play menu and palette: **Run in Browser** (`Cmd::RunInBrowser`, `cargo xtask run web`,
  held in `play` so Stop ends the server) and **Export Web Package** (`Cmd::ExportWeb`,
  `build web --release --out dist/web`, a toast when it ends). `App::web_command` builds
  both command lines (the engine's xtask by manifest path, `--project` outside the engine).
- The Inspector grew with the Web: a kittest click on a section header below the fold
  must use `click` (it scrolls into view), not `get_by_label(..).click()`.

## Audio inspector and Mixer (issue #53, ADR 0021)

- Assets › a sound or music track: `panels/audio.rs` measures it on every platform with
  the bake's own calls (`decl.audio_settings`, `resolve_source`, `decode_master`,
  `audio::encode`, `Encoded::snr_db`, `Encoded::footprint`) on a worker, keyed on the
  manifest text and the project generation. Codec and rate per platform, stream, loop,
  bus and Vorbis quality go to the manifest through `manifest::edit::set_audio_platform`
  / `set_audio_key` (comments kept; "default" removes the key). N64 Opus has no host
  decode: no SNR, no preview, an estimated size (≈).
- SNR colors use `audio::snr_floor` — the floors `asset-pipeline/tests/audio_codecs.rs`
  asserts (VADPCM 25, DSP-ADPCM 30, Vorbis q6 26 dB).
- The Mixer tab edits `assets/audio.toml` (`MixFile`): written when the control is let
  go, reloaded live on an outside edit, an invalid file shows its error and keeps the
  last good mix. Mutes there are preview-only.
- Budget lines (scene settings and the Game view HUD): storage per platform, resident
  RAM, streamed count and the per-stream buffer, from `Encoded::footprint` — the same
  numbers as `cargo xtask audio report`.
- egui pitfalls this hit:
  - A `Slider`/`DragValue` with `max_decimals` or `step_by` snaps the bound value and
    reports `changed()` every frame unless the value already sits on its grid. Pre-round,
    or the editor rewrites the file every frame.
  - Never call `widget_info` on a Slider response: its rect covers the value box and the
    layout audit flags the overlap. Name it with `panels::audio::name_slider`.
  - `theme::prop(ui, "X", …)` next to a widget named "X" gives two nodes with that label:
    query with `get_by_role_and_label`.
  - kittest 0.35 has no `set_value`: send `AccessKitActionRequest { SetValue,
    NumericValue }` (`ui_tests::set_value`); close combo lists left open by
    `click_accesskit` with `egui::Popup::close_all(&h.ctx)`.
  - Lines that appear when a worker finishes shift what sits below them: draw the same
    number of placeholder lines while measuring.

## Quality tab and the Game view's preset (issue #55, ADR 0023)

- The bottom dock's Quality tab (`panels/quality.rs`) edits `assets/quality.ron` (or what
  `[pc.quality] presets` names) through `quality.rs::QualityState`: one column per
  preset, one row per setting, Reset per changed preset, an eye that previews the
  preset in the Game view. Edits are written once the control is let go (only what
  differs from the built-in values, `QualityFile::from_table`); an outside edit reloads
  live; an invalid file shows its error and is never written back. `[pc.quality]
  default` is shown, edited in `trino.toml`. Same file and checks as `cargo xtask
  quality set|reset|check`.
- The Game view's PC and Web profiles have a preset dropdown ("Game view quality") and a
  "Dynamic resolution" checkbox; the console profiles have none (fixed quality). Play on
  the PC profile passes the preset as `TRINO_QUALITY`. The budget HUD line reads
  `Quality Low · 3D 0.81× (dynres 0.50-1.00) · MSAA off · AO off`
  (`budget.rs::quality_line`).
- Proof: `ui_tests::quality_tab_writes_the_presets_and_the_game_view_previews_them`
  (`--ignored --test-threads=1`) and the layout audit's "Quality tab" and "PC Game view"
  steps. Screenshot: `TRINO_EDITOR_TAB=quality TRINO_EDITOR_SCREENSHOT=q.png cargo xtask
  editor`; a preset in the Game view: `TRINO_EDITOR_TAB=game TRINO_EDITOR_GAME=pc
  TRINO_EDITOR_QUALITY=low,dynres`.

## Asset groups and the Memory tab (issue #56, ADR 0022)

- `src/groups.rs`: the manifest's groups (re-read when its text changes, so an agent's
  edit or `cargo xtask assets group` shows at once), each asset's groups, the Assets
  chip filter, and the memory plans of the four console tiers (`TIERS`), measured on a
  worker keyed on the manifest and the bake generation. `toggles()` is the chip row the
  scene's Requires and a cell's Groups use (an undeclared group shows as a warning chip
  to take off).
- Assets panel: a Groups row of chips (All, each group with its count, "new group"):
  click filters, dropping a tile on a chip moves it there (`Cmd::SetAssetGroups`, the
  same manifest line `assets group` writes). A tile shows its group as a pill; its
  context menu has a Groups submenu (picking boot resets; another drops boot).
- Inspector: the scene settings' Asset groups (Requires, the cells that stream, `assets
  check`'s problems, per-tier %, a button to the Memory tab); a Cell's Groups.
- `src/panels/memory.rs`: one card per tier (RAM split, the open scene's bar, by
  category, every group). The Game view HUD adds `<target> assets used / budget RAM (%)`
  under its RAM line (`budget::assets_ram_line`).
- UI test: `ui_tests::asset_groups_chips_requires_cells_and_memory`.

## Accessibility tab (issue #60, ADR 0027)

`access.rs` (`AccessState`: the palettes, `preview` = the views' simulation, the
checklist) and `panels/access.rs` (the tab, `simulation_menu` for View › Accessibility
simulation). The tab writes `assets/palettes.ron` through `write_echo` and then marks the
checklist stale (it reads the file: running it before the write showed the old result);
the watcher reloads outside edits and marks it stale on any `assets/` or `ui/` change.
`TabView::ui` copies `preview.cvd` into both viewports' `cvd_view` every frame; the
viewport re-renders when it changes (`cvd_rendered`). The UI tab takes the same
settings (`UiScreens::access`, part of its render key). The colors table's header names
the modes too: a kittest click on "Deuteranopia" must pick the first match.

### Authoring accessibility in the inspectors (issue #96)

- **Assets › Audio › Caption** (`panels/audio.rs::caption_section`): the key combo
  ("Caption key": none, "New key…", every table key), the texts per language with
  "missing in" warnings, checkboxes "Important"/"Direction", drag values "Caption
  priority"/"Caption seconds", "Caption place" + Preview. Edits are `Cmd::SetAudioKey`
  (`manifest::edit::set_audio_key`'s caption keys). The keys are read apart from the
  codec inspection (`AudioView::caption`, keyed on the manifest's text) so a checkbox
  never waits on "Measuring codecs…". New key: `Localization::add_key_everywhere`, then
  the app's usual `take_writes`. Preview: `AccessState::caption` (a core `Captions`
  queue at the simulated settings, mode forced to All), drawn by the Game view after its
  2D (`ViewInput::captions`), ticked in `App::ui`.
- **Icons**: the UI tab's "Icon (color vision)" row (`ui_screens.rs::cvd_icon_row`: a
  sprite path, its size shown, a hint from `trino_scene::access::icon_hint`), and Assets ›
  Texture › Color vision (`panels/texture.rs::cvd_icon`, `Cmd::SetSpriteIcon` →
  `manifest::edit::set_sprite_icon`; `Textures::icon` reads the manifest apart, like the
  caption).
- **Inspector › Model › Color slots** (`slot_colors`): one "Slot n color" combo per slot
  the mesh uses (`Mesh::slots_used`): Baked, Color (a picker), or a semantic color of the
  Accessibility tab's palettes; a swatch in the simulated mode. **Add component ›
  Outline** (`outline_component`: color, width, radius or the model's).
- **Views**: `viewport::view_params` swaps a semantic slot through the palettes the tab
  edits (`AccessState::view()`: the simulated settings while the simulation is on, the
  defaults otherwise) and draws an outlined item's ring first in simulated high contrast.
  Both are in `RenderKey`. Tests: `audio_inspector_authors_a_sounds_caption`,
  `icons_for_color_vision_on_nodes_and_sprites`, `palette_slots_and_outlines_in_the_inspector`.

## Project tab (issue #61, ADR 0029)

- `shipping.rs` (state) + `panels/shipping.rs` (UI): **Achievements** edits
  `assets/achievements.ron` (written when the user settles, like the Quality tab; outside
  edits reload through the watcher), runs `trino_scene::services::check` every frame,
  writes the lock and Steam's files (`trino_asset_pipeline::services::export_steam`, the
  CLI's function), and previews the engine's list and popup in a `Preview` on the N64
  look (Test unlock pushes a popup there). **Packaging** sets `trino.toml` keys through
  `App::write_ship_key` → `trino_asset_pipeline::ship::set` (comments kept, refused
  values rejected) and runs `cargo xtask package pc|deck check` as a job
  (`App::run_xtask_job`, `shipping.job` polled in `ui`).
- One tab with two pages, in the center dock: two more tabs didn't fit the bars at
  960×600. `trino.toml` is watched when it exists.
- Tests: `project_tab_edits_achievements_and_packaging_as_text`, the layout audit visits
  both pages.

## Physics (issue #66, ADR 0035)

- **Scene view gizmos** (`viewport.rs::colliders`, shown while Colliders is on), each
  drawn as what `trino_core::physics` collides against:
  - boxes in green, rings for round shapes;
  - one-way boxes in cyan with an up arrow;
  - ramps as their wedge (`wedge`, from `Collider::world_solid`'s turned direction);
  - mesh colliders as their triangles (from `Project::collision`, the baked `TCOL`
    blobs);
  - triggers filled translucent;
  - character bodies in pink with their step height.
- **Inspector:**
  - Collider: Ramp (size, rises toward, the slope in degrees), Mesh (a combo of the
    models with a baked collision, warned otherwise), Layer (the project's names; the
    first is the default, written as no `layer`), One-way (boxes);
  - Add component › Character.
- **Project › Physics** (`panels/shipping.rs::physics`): the layer list and the matrix
  checkboxes.
  - They write `assets/physics.ron` at once.
  - Each checkbox has an accessible label `a × b`, so kittest can press it.
  - An outside edit of the file reloads `lib.physics` (the watcher, `app.rs`).
- **Play here + Simulate controller** (`play.rs::start_with`):
  - the showcase runtime gets the project's collision blobs (`attach_mesh`) and, with
    the toggle, `use_controller(Character::DEFAULT)`;
  - a scene with a `character` body uses the controller without the toggle;
  - the overlay reads `ShowcaseGame::controller_debug()` through the game's own camera.
- **Budget HUD:** `budget::collision_line` counts solids, one-way, ramps, triggers and
  mesh triangles against the console's limit, priced at
  `N64_COST.us_per_collision_solid`.
- **Test:** `physics_layers_inspector_and_play_here_controller`, and the layout audit
  visits Project › Physics.

## Profiler tab (issue #62, ADR 0030)

- `profiler.rs` (state, pure and unit-tested: `TimeView` zoom/pan, `lanes`, `visible`,
  `measured_session`, `list_traces`, `parse_hook`, `load`) + `panels/profiler.rs` (UI).
  Everything goes through `trino-trace`, the crate `cargo xtask trace report|diff` uses:
  the tab and an agent read the same numbers.
- Lists `target/traces/*.json|*.log` of the project (Refresh button, re-listed every
  poll). Trace A (file + session combos, accessible names "Trace A", "Session A") drives
  the timeline, the frame view and the Zones table; trace B ("Trace B", "none" closes it)
  adds the Diff (B − A) table: Δ mean, %, Δ p95 (+ A/B means and Δ/frame when wide), red
  when B is slower, green faster, faint within 2 %; `new`/`gone` for zones on one side.
  B's session follows A's through `pair_sessions` until one is picked.
- Timeline: painted (`paint_tracks`), a row per track and depth, frame marks, a ruler;
  wheel (or pinch/Ctrl+wheel) zooms around the cursor, drag pans, double-click or Fit
  shows everything. It sits outside the tab's scroll area and zeroes
  `smooth_scroll_delta` when hovered, so the wheel never also scrolls the tables. Its
  accessible names: "Timeline", "Frame flame graph". Hover text: name, track, duration,
  start, depth. Zones under ~1.5 px on a row merge with their neighbour (the PC's 1 MB
  trace stays fast).
- The frame view: ‹ slider › over `frames`, that frame's `frame_range` as a flame graph.
- Tables are rows of fixed-width cells (no horizontal scroll: the layout audit). Above
  1000 px with B open, Diff and Zones sit side by side.
- Live: both files are polled once a second (`ProfilerState::poll`, `(mtime, len)`), the
  panel asks for a repaint after `POLL`. A reload that fails (a log caught mid-write)
  keeps the last good trace, says so faintly, and retries on every poll. Following
  `pc.log` while `cargo xtask run pc --trace` runs is the live view of a Play run.
- Files load through `trino_trace::chrome::load`, which tries JSON first and then
  `TRINO_TRACE:` lines (logs start with `[ares]`/`[game]`: the first character can't
  tell them apart).
- Estimated vs measured: the scene settings' Platform budget has "N64 measured X ms
  (session, n frames)" under "N64 ≈" when a `target/traces/n64*.json` holds an `n64-*`
  session of that scene with two frame marks (`n64-<scene>`, else `n64-<scene>-…`; never
  another scene's: the showcase once read the castle64 hub's 20 ms beside its own 25.8 ms
  estimate; newest file first; re-read when the files change). It shows the frame's
  work, mark to mark less the `begin` zone (the vsync wait), as `N64_COST` and
  `test n64`'s `frame_us` count it; a `--trace` ROM's zones and its audio poll still
  make it read a few ms above the gated number. Its **Profiler** button opens that trace
  and session here. Not in the Game view HUD (painted; kittest can't see it).
- Tests: `ui_tests::profiler_tab_reads_compares_and_follows_traces` (A as Chrome JSON, B
  as a log, a live reload, the measured line and its button), the layout audit's
  "Profiler (empty)" and "Profiler A vs B" steps, unit tests in `profiler.rs`.
- Screenshots:
  `TRINO_EDITOR_TRACE=target/traces/n64-trace.json@n64-hub
  TRINO_EDITOR_TRACE_B=target/traces/n64-trace.json@n64-cpu-hub
  TRINO_EDITOR_SCREENSHOT=p.png cargo xtask editor .`
- `section_title` upper-cases its text: query "DIFF (B", not "Diff (B". `query_by_label`
  panics on two matches (a zone name is in both tables): use `query_all_by_label`.

### Reports and A/B views (issue #79, ADR 0038)

- The tab's mode row (`profiler::Mode`: Timeline, Reports, A/B) above everything; the two
  new views live in `panels/profiler_reports.rs`, their state in `profiler::Reports`
  (files, A, B, the A/B report; polled with the traces, reloaded when a file changes).
- **Reports**: the Game view's PC frame first (`LiveFrames`, the last 120 of
  `viewport::Stats` — ms, `FrameStats`, `PcFrameTimes` — pushed only while the tab draws,
  a bar strip with the 16.7 ms line), then a `target/perf/*.json` report
  (`trino_trace::perf::PerfReport`, what every `cargo xtask test n64` writes): a stage bar,
  stages, T&L work, backend counters, zones, the RSP fit, the CPU samples; report B adds
  "B − A" columns. Combos "Report A", "Report B". "Run on N64 (ares)" / "Run on 3DS
  (Azahar)" start `cargo xtask test n64|3ds --trace` through `App::run_xtask_job` (one job
  at a time, the Project tab's); the files reload when the run writes them.
- **A/B**: `ab.json` (`perf ab`): scene buttons, a line per stage with each arm's mean
  (min–max) and its delta to the base, and a strip per stage with a dot per padding and
  the mean as a tick (base grey, head accent, control amber). The "work is identical"
  line says whether a shift can be layout.
- **Attach to Play**: Play (`toggle_play`) started while the tab drew in the last 2 s
  (`is_shown`) runs the game with `--features trino-core/trace` and
  `TRINO_TRACE=target/traces/pc.log`, and `profiler.follow` opens that file as trace A
  (Timeline) once it appears.
- Deltas use U+2212 (`−17`, `−0.90 ms`), as `fmt_delta_us` does: tests query that
  character, not `-`.
- Tests: `ui_tests::profiler_reports_ab_and_play_attach` (fixtures from log lines through
  `trino_trace::perf::Collector`), the layout audit's "Profiler reports A vs B" and
  "Profiler A/B" steps.
- Screenshots: `TRINO_EDITOR_TAB=profiler TRINO_EDITOR_PROFILER=reports
  TRINO_EDITOR_PERF=target/perf/n64-hub.json TRINO_EDITOR_SCREENSHOT=p.png cargo xtask
  editor .`

## Stereo 3D (issue #63, ADR 0032)

- **Game view on the 3DS (and New 3DS):**
  - The stereo dropdown lists `StereoView::ALL` (Off by default). A 3D slider (0..1)
    shows while a view is on, and both are pushed to the renderer every frame.
  - `render()` calls `set_stereo` right after `begin_frame`, from
    `Viewport::stereo_for(scene)`: the scene's `environment.stereo`, else
    `StereoDef::default()` while a preview is on, so authors tune before writing the
    block.
  - The budget HUD adds `stereo ×2: … tris · … GPU passes · … CPU draws`
    (`Viewport::stereo_hud_line`).
  - Hook: `TRINO_EDITOR_STEREO=<view>[:slider]`.
- **Inspector › Stereo 3D:** writes `environment.stereo` through the environment edit
  path, so it saves to RON and undoes like Shadows and AO.
- **Scene view › View › Convergence plane:** a 400:240 grid at `convergence` in front
  of the scene's game camera, shown while the scene has stereo or the preview is on.
  `TRINO_EDITOR_SCENE_EYE=x,y,z` moves the Scene view's eye: it opens at the game
  camera, where overlays anchored to that camera fill the view.
- **Test:** the kittest `stereo_section_game_view_preview_and_convergence_plane`. The
  HUD is painted text that kittest can't find, so test a HUD line through a `Viewport`
  method. A `theme::prop` label doesn't name the DragValue or Slider beside it: use
  `panels::audio::name_slider` so `set_value` finds it.

## Post-processing (issue #64, ADR 0033)

- Inspector › Post-processing (scene settings) writes `environment.post`; the combos
  are named `Post tonemap` and `Post grading` for kittest, the exposure `Post exposure`.
  `TRINO_EDITOR_INSPECT=post` scrolls to it.
- View › Post-processing view sets the Scene view's `PostView` (game, on, off, bloom);
  `TRINO_EDITOR_POST=game|on|off|bloom`. The Game view always shows the game's.
- A console's Game view uploads the models' graded twins (`ModelAsset::tmdl_for`) and,
  when the manifest bakes the scene with `bake_grading`, grades its environment
  (`Viewport::console_grading`).
- Add component › Glow; glows draw in both views where the profile has no bloom.
- Add component › Foliage (rules, area, density, seed; issue #374). The products stage
  makes the plants off the UI thread; the Scene view draws all of them, the Game view
  thins them by distance as the preset does, and Play here draws them the same way. They move in the scene's wind (Inspector ›
  scene settings › Wind); a windy scene with plants re-renders every frame.
- The paint brush (B) on a selected lawn paints its plants (`tools/plant_brush.rs`, under
  `tools/brush.rs`'s `Brush`): Density, Erase, Smooth, Take out; a lawn that also has a model
  has a Masks/Plants switch. A stroke is one undo step of `<paint>.plants.ron`
  (`ViewAction::Paint` with `PaintKind::Plants`). Kittest: `ui_tests_plants` (ignored).
- The Accessibility tab's Daltonize sets `preview.cvd_filter`, copied to both views'
  `cvd_filter` each frame (`TRINO_EDITOR_ACCESS=cvd=deuteranopia,cvd_filter=on`).
- Kittest: `post_section_view_modes_glow_and_the_correction_preview`.

## Players, replays and the Net tab (issue #67, ADR 0036)

- **The Play here bar** (`viewport.rs` › `play_bar`, Game view while playing):
  - **`Rec`** (`ViewAction::RecordPlay`): restarts the scene, then `begin_recording`.
  - **`Save (n)`**: writes `recordings/<scene>-<n>.trec` (`App::save_recording`).
  - **`Replay` ▸ file** (`App::replay_here`): restarts the scene, then `load_replay`.
  - **The scrubber.** ⏮ / ⏯ / one frame, a slider, `n / total` and the hash status.
    Any seek pauses, then `PlaySession::seek` loads the nearest snapshot (every 60
    frames) and re-simulates.
  - **The players combo and seat modes** (`play::PlayersSim`): P1 WASD + F G R T, P2
    arrows + K L I O, P3/P4 as a bot, an idle pad or a copy of P1.
  - **The play logic** lives in `play.rs`, which needs no UI:
    `records_replays_and_scrubs_a_scene` covers it.
- **The Net tab** (`panels/net.rs`, state in `net.rs`):
  - its settings write `trino.toml` through `trino_asset_pipeline::net::set_in`, the
    same as `cargo xtask net config set`;
  - Start runs `cargo xtask net local …` (and the lobby) in the background and shows
    the instances' `TRINO_NET` lines and the command.
  - **It isn't in the default dock**, because the center strip is full at 960 px.
    `Cmd::FocusTab` pushes a missing tab into the focused leaf (View ▸ Go to Net view,
    `TRINO_EDITOR_TAB=net`).
  - **Name its sliders** for kittest: `row()` puts the label beside the slider and names
    the slider `<label> value` (`audio::name_slider`). A `Slider::text` label duplicates
    the name and `get_by_label` finds two nodes.
- **Hooks:**
  - `TRINO_EDITOR_REPLAY=<file>` (with `TRINO_EDITOR_REPLAY_FRAME=N`: paused there);
  - `TRINO_EDITOR_PLAY=record`;
  - `TRINO_EDITOR_PLAYERS=2`.

  Screenshot: `TRINO_EDITOR_TAB=game TRINO_EDITOR_REPLAY=target/recordings/
  showcase-demo.trec TRINO_EDITOR_REPLAY_FRAME=200 TRINO_EDITOR_SCREENSHOT=…`. Write the
  demo recording first: `cargo test -p trino-editor write_demo_recording -- --ignored`.
- **Proof:** `play_here_records_replays_and_the_net_tab_writes_trino_toml`
  (`--ignored --test-threads=1`) and the layout audit's "Net tab", "Play here recording"
  and "Play here replay".

## Damaged assets and the Saves tab (issue #68, ADR 0037)

- **`Project::reload` uses `load_dir_report`**: every intact asset loads, each damaged
  one is in `Project::load_errors` (logical path, file, message). `app::log_load_errors`
  turns each into a Console error with a **Re-bake** button (`log::Action::Rebake`,
  `Log::push_with`, `Log::take_action`), once per message. `App::rebake` bakes everything
  again (the bake rewrites a file whose bytes differ, so a damaged one is replaced from
  its master), re-uploads every sprite and model to both views and toasts the result.
- **The Saves tab** (`panels/saves.rs`, `Tab::Saves`, palette "Go to Saves view",
  `TRINO_EDITOR_TAB=saves`): the saves in `<project>/target/save/` (a slot pair counts
  once by its base path), decoded read-only by `trino_asset_pipeline::saves::inspect`,
  the same report as `cargo xtask save inspect --json`. Rescan after a Play.
- Flows: `ui_tests.rs::damaged_assets_rebake_from_the_console_and_saves_decode_in_their_tab`
  and the layout audit's "Saves tab".

## Rules when changing the editor

- Keep everything text-backed: a UI action must end in a file an agent could also write.
- New structural edits go through `Cmd` (undo + echo guards stay correct).
- Watcher paths are compared without `./` (`Library::logical_for_file` normalizes) — use
  root `Path::new("")`, never `"."`.
- Views re-render only when their `RenderKey` changes, so it names everything that changes
  the picture: a toggle, and the end of a preview or of a flash as much as its start. What
  it leaves out stays on screen as it was: a still view is not drawn again later. What
  plays raises `App::rev` on every frame (`has_anim`: on the PC, or on the console the Game
  view shows). A new input of a view's picture goes in the key and in
  `ui_tests_kept.rs::a_still_view_shows_each_change_of_its_picture`. Request a repaint for
  anything animated (toasts, flashes, camera easing).
- Hand-painted widgets must expose `widget_info` (accessibility), otherwise screen
  readers and the kittest flows cannot find them (see the Hierarchy rows).
- Extend `ui_tests.rs` for new panel flows (run them with `cargo test -p trino-editor
  ui_tests -- --ignored --test-threads=1`: they set the cwd and env). They open a temp
  copy of a scene, so they
  never write repository files. A flow that runs file-writing `Cmd`s (save, prefabs,
  materials, fake objects, new scene) runs the `App` in a copy of the engine's content
  (`temp_project_app`); push `Cmd`s into `h.state_mut().cmds` and step two frames.
- **A test's project starts baked** (`ui_tests::engine_content`): the engine's content without the
  old street is copied and baked once for the process, and each project copies the baked folder with
  its record, so it bakes only what the test changed. Never copy the repository's `assets/` into a
  project by hand: one big asset group, baked again by each test, took the suite on macOS past its
  60 minutes (2027-01-01).
  A file a test writes under `scenes/` takes a name the manifest has no entry for: the engine's own
  `[scenes.door]` baked a test's `door` part alone, and the Console got its errors (#381).
- **A layout audit judges a settled frame** (GitHub #72). Background work (a rebake, a
  file reload, a worker's measurement) lands in whatever frame it finishes in, and
  egui sizes some layouts from the frame before, so that one frame can mix two layouts;
  and a new toast's first frame (egui's sizing pass for a new area) puts its labels in
  the accessibility tree at a provisional place mid-window. Under load that was 3
  failed runs in 20. `layout_audit::assert_clean` takes `&mut Harness` and `settle`s;
  don't audit a `Harness` you just stepped some other way, and keep overlays on a
  floating layer (`Order::Tooltip`). The `click` helper's `Widget`s need
  `floating: false`.
- **Windows, menus and dialogs are front layers** (`Widget::front`: any layer above
  `Order::Background`). They cover the panels by design, so the audit compares a front
  widget only with other front widgets; an open menu or dialog can be audited
  (`assert_clean` after `click(&mut h, "File")`).
- **A new shortcut goes after the longer chords that contain it.** egui's
  `consume_shortcut` matches when the pressed modifiers include the pattern's, so
  Ctrl+S would take Ctrl+Shift+S: check Ctrl+Shift+S first (`App::shortcuts`).
- **Nothing a person did may change a scripted run.** Remembered state (the last
  scene, an update check) is read only when `scenes::interactive()`; a hook an agent
  sets must give the same window on every machine. It is written only then too
  (`scenes::remember`): a scripted run or a test leaves no trace in the project.
- **A panel that owns a file checks the file before it writes.** The graph editor
  (`GraphEdit::write_def`) refuses to write while the text on disk does not parse, or
  differs from what it last read or wrote (an agent's edit between two polls: it
  reloads instead), and an outside reload clears its undo history, so Ctrl+Z never
  writes an older graph over someone's edit. Give any new file-backed panel the same
  three rules.
- **A kittest step is a quarter of a second** (egui_kittest's default `step_dt`), and
  the Scene view clamps a frame to 0.1 s: a flight held for 36 steps covers 50 m.
  Tests that only check a direction don't care; a recording or anything timed builds
  its harness with `temp_project_app_timed(size, 1.0 / 60.0, ..)`.
- **`OrbitCam::look_from` and Frame Selected set an eased goal.** Step the harness
  (40 or more steps) before reading `cam.eye()`, or the test reads the old view.
- **Validate on a real project, not only the engine's content.** `cargo test -p
  trino-editor crawl_a_project -- --ignored --test-threads=1` with
  `TRINO_EDITOR_CRAWL=<project dir>` opens that project in the headless editor and
  walks it: every tab, every scene (open, select, switch, close), every prefab (enter,
  leave), an asset of each kind, every animated model and its clips, Play here, and
  what Play would run. It fails on a Console error or a layout problem and writes
  `report.txt` and a picture per step to `target/evidence/crawl/<project>/`
  (`TRINO_EDITOR_CRAWL_OUT`). `TRINO_EDITOR_CRAWL_PLAY=<seconds>` also presses Play
  for real: it waits for the build, holds the game to still be running after that
  long, and stops it (run it inside `gamescope --backend headless` with a null ALSA
  device, so no window or sound reaches the desktop). The project's content is not
  changed; as whenever the editor opens a project, its bake goes to the project's
  `target/` and missing content folders are created empty. Without the variable it
  crawls a temp copy of the engine's content. It found what the engine's own scenes never showed: a 256×2776
  font atlas past the texture limit, the Animation tab ignoring a new selection, a
  Level tab with a "No such file" error.
- **A preview texture is fitted before upload** (`textures::fit`): a thumbnail to 256
  px, an inspector preview to the GPU's largest side. A game's atlas can be taller
  than a texture may be, and egui asserts on it.
- **`click(&mut h, label)` needs a label only one widget has.** "Create Empty" also
  matches "Create Empty Child": push the `Cmd`, or click the longer label.
- **Kittest input is not a person's input.** It injects egui events; a keyboard and a
  mouse go through the window layer first (clipboard keys become events, a compositor
  may take a chord). Before calling an input flow done, drive the built editor with
  real input in a headless compositor (below, "Real input without a desktop").
- **The event loop waits for a frame without spinning** (`pacing.rs`, `main.rs`).
  eframe sets `ControlFlow::Poll` after asking for a redraw; on Wayland the redraw
  comes with the frame callback, so the loop turned without rest: one core at 100 %
  for as long as the editor was open, hidden and locked included. `main` runs eframe
  through `eframe::create_native` and `pacing::Paced`, which forwards every event and,
  before each wait, turns a poll into `WaitUntil` 2 ms ahead (100 ms once no redraw was
  delivered for 250 ms). An event still wakes the loop at once. `Pace` holds the rule
  and is unit-tested without a window. Measured: 99 → 34 % of a core shown (61 fps
  before and after), 99 → 0 % hidden, Ctrl+S to the file 61 vs 59 ms; X11 unchanged
  (37 %, it never span). A change to `main`'s run path needs the three smoke runs on
  Wayland and on X11.
- **`Response::lost_focus()` reads the memory when it is called.** A field that calls
  `request_focus()` on every frame takes the focus back before the check: the
  Hierarchy's rename never ended (Enter, Esc and a click all dropped the focus, and the
  next line took it again), and the dialogs' Name field kept the keyboard from their
  other fields (a size typed into a fake object went into its name). Ask for the focus
  once (when nothing holds it, or on the field's first frame) and read `lost_focus()`
  first. A field that ends on a key consumes it (`consume_key`), or Esc goes on to
  deselect.
- **A shortcut a person uses after a click elsewhere belongs in `App::shortcuts`, not
  in a view's "while hovered" block.** Q W E R and F worked only with the pointer over
  the Scene view; someone who had just clicked a Hierarchy row pressed E and nothing
  happened. The view keeps its own copy (same result); `shortcuts` returns early in a
  flight, in a text field and while the window is closing.
- **State typed in one document must not follow into another.** The Hierarchy's search
  stayed when a prefab opened: "tree" hid the tree prefab's own parts behind an arrow
  that opened onto nothing. It is cleared when `doc.path` changes
  (`hierarchy_filter_doc`).
- **A double-click on a prefab opens it** (Unity's Prefab Mode), on any other asset
  adds it to the scene; the tile's tooltip says which.
- **The Hierarchy follows the selection, once.** A selection made in a view, the
  palette or a budget's reason scrolls its row into view and opens the groups above it
  (`hierarchy_revealed`, `App::open_ancestors`: a prefab instance opens through
  `expanded`, any other group through `collapsed`); a group the person closes
  afterwards stays closed, and a row the search hides is not tried again. In a scene
  of hundreds of entities the selected row used to stay wherever the list was.
- **Enter confirms a dialog from its name only.** In a dialog with a Name field, Enter
  in another field (a size being typed) ends that field's edit; from the name, or with
  no field active, it creates (`dialogs.rs`, `focus_at_start`).
- **A real keyboard's Shift+A is the keysym `A`.** A harness that sends Shift + `a`
  may get a plain `a` through the VNC server; send the uppercase letter in chords with
  Shift (`chord shift+A`, `chord ctrl+shift+P`).
- **Two clicks in a kittest test are a double click only with real-time frames**
  (`temp_project_app_timed(size, 1.0 / 60.0, ..)`: the default step is 0.25 s, past
  egui's double-click window), and two double clicks need a second between them or the
  second pair counts as a third and a fourth click.
- **The Scene toolbar must fit before the axis widget at 960x600.** Its last buttons
  show only while `available_width` has room; a new button needs the same guard or the
  layout audit fails at the minimum size.
- **Animate by egui's frame time, never `Instant::elapsed`.** The particle preview aged
  bursts by wall time, so a slow (loaded) frame killed particles between two test
  frames; `ui.input(|i| i.stable_dt).min(0.1)` is real time for a user and a fixed
  0.1 s per kittest step (default `step_dt` 0.25). A test counting live particles
  gives them a long `life`.
- **Never assert on `log.last()` after a command.** The watchers (asset rebakes, text
  files) log on their own schedule, and on CI's slower lavapipe runner a late
  "reloaded …" landed after `NewScene("Bad Name")`'s error, failing the flow on main
  and on PR #44. The flow's `cmd` returns the lines logged while it ran; look for the
  message among them (`said`).
- A widget that only needs `&mut egui::Ui` and data (no `App`) is tested without a GPU
  in `widget_tests.rs` (`Harness::new_ui_state`). Install the theme on the first frame
  (`theme::install`) before drawing anything that uses the bold font family, or epaint
  panics.
- Gizmo hit tests: `point_in_quad` treats an edge-on (zero-area) quad as empty. Before,
  in a side view the ground-plane handle took clicks meant for the X axis.
- After UI changes, take a screenshot with the hooks above and look at it before claiming
  it looks right — at the minimum size too (`TRINO_EDITOR_SIZE=960x600`).
- **The orthographic view is a near-orthographic stand-in.** The engine has no
  orthographic projection, so `OrbitCam::camera` backs the eye off (≥ 2 km) with
  a field of view that keeps the target plane's size. The core's sin/cos are ~1%
  off near 0, so the angle is solved with the core's own cotangent. At that
  distance, depth `1 - NEAR/z` in Depth32Float would resolve only metres, so
  `Viewport::render` draws the world scaled around the target
  (`RenderCam::world`, 1 unit from the eye).
  - A new draw in `render` goes through its `place()`. Fog goes through
    `RenderCam::fog`, LOD is measured from `cam.eye()` (the orbit eye), and the
    render key includes the field of view (ortho zoom changes only that).
  - Overlays, picking and the gizmo use the unscaled `camera()`; a unit test
    holds the two to the same pixels.
- **Fly mode owns the keyboard.** While RMB is held on the Scene view,
  `Viewport::flying()` is true. `App::shortcuts` and the view's own key block
  then stand down (Shift+A would open the fake-object dialog mid-strafe). Gate any
  new single-key or Shift shortcut the same way. `App::shortcuts` also requires RMB
  to be down. If another tab hides the Scene view mid-flight, the view never sees
  the release, and its flag would mute Ctrl+S and undo.
- **A gizmo drag takes the handle under `pointer.press_origin()`.** egui reports
  `drag_started` only after the pointer passes its threshold. Hit-testing where
  the pointer is by then grabbed a neighbouring handle on a quick drag (the thin
  ground square became the X axis), and it lost the first pixels of motion.
  `ui_tests::gizmo_drags_grab_the_handle_under_the_press` guards it.
- **Ambient occlusion in the views (ADR 0014):** `Viewport::render` passes the scene's
  `env.core_ao()` through `RenderCam::ao` (radius and bias are lengths: the
  near-orthographic world is scaled). The Scene view has its own `ao_view` (toolbar menu
  and View › Ambient occlusion). A change of mode re-renders through `ao_rendered`, not
  the `RenderKey`. `Stats::ao` says whether the pass ran. Only the native profile runs
  it: the Game view's N64/3DS show the baked AO.
- **Shadows follow the same split as AO** (ADR 0025): `env.core_shadows()` and
  `resolved.receivers()` go to the renderer every render. The Scene view has its own
  `shadow_view` (the sun-on-horizon toolbar menu, View › Shadow view), re-rendered
  through `shadow_rendered`; the Game view always draws `ShadowView::Game` at the
  previewed profile's tier (blobs on N64, planar on 3DS, the map on PC). The View
  submenu is "Shadow view", not "Shadows": kittest's label queries would hit the
  Inspector's Shadows header too.
- **The Scene view's floating toolbar is full at 960×600.** The AO menu pushed the
  camera button onto the axis widget, and the layout audit failed in two flows. A new
  toolbar button checks `ui.available_width()` and steps aside when there's no room
  (`viewport.rs` › `room`), with the same action kept in a menu (View).
- **A radio menu must close itself.** `ui.radio_value` inside `menu_button` leaves the
  menu open, and the next click (a test's, or the user's) only closes it. Call
  `ui.close()` on `clicked()` (`viewport::ao_menu`).
- **Toasts cover the Inspector's lower right.** A test that saved or undid just before
  clicking a button there can hit the toast. Click such buttons with
  `click_accesskit()` (the AO bake flow).
- **Kittest pointer details:**
  - `drag_at`/`drop_at` are Primary only. For MMB/RMB, send
    `Event::PointerButton` yourself.
  - Set held modifiers with `h.input_mut().modifiers`: they persist across
    steps, and each queued event is its own step.
  - Screen positions of world points: the Scene view's image has its top-right
    corner at the axis widget's centre plus (48, -52), and its size is
    `scene_view.internal_size()`. Build a `gizmo::Proj` from that, not from a
    guessed panel rect.
  - The env hooks can't hold a drag or switch the projection. To look at those,
    render mid-flow with `h.render()` from a scratch `#[ignore]` test (saving the
    PNG to the scratchpad), then delete the test.
- **Layout must hold at 960x600.** `ui_tests::editor_layout_is_clean_at_minimum_and_default_sizes`
  runs `layout_audit` over the whole window; widget tests run it on a panel at several
  widths. What broke before it existed: the Inspector's sliders and long check box
  labels widened the panel past the window (one wide row widens every row after it in an
  egui `Ui`), the Assets tabs ran under the Inspector, and a long scene path overlapped
  the toolbar. The rules that fixed them:
  - rows go through `theme::prop` (truncating text, slider width from the space left)
    and `theme::vec3_row` (fewer decimals when narrow);
  - a combo followed by an icon button is `available_width() - 38`;
  - long free text in a row is `Label::truncate()` (or `elide_start` for paths);
  - tab strips use `horizontal_wrapped`;
  - the dock gives the Hierarchy ≥ 200 px and the Inspector ≥ 300 px (`default_dock(width)`,
    built on the first frame).
- **The layout audit judges overlaps on what shows.** Accessibility rects are unclipped,
  so a scroll area's hidden rows "overlapped" the Assets panel under the Animation tab.
  `layout_audit::widgets(h, Some(&h.ctx))` matches each node to egui's own widget rect and
  uses its clipped `interact_rect` (sideways overflow still uses the full rect: text wider
  than its panel is a bug even when clipped).
- **Icon buttons need an accessible name** (`theme::named_icon_button`): a tooltip is not a
  label, so kittest (and a screen reader) can't find "Pause" by its glyph.
- **Kittest clicks need the widget on screen.** A panel's content below the fold has rects
  past the window or its scroll area; `ui_tests::click` first sends accesskit's
  `ScrollIntoView` (`Node::scroll_to_me`), then wheels the panel (over a visible part of
  it) until the widget fully shows. The wheel alone failed once a button sat above a
  3D preview: the wheel landed on the preview, which zooms instead of scrolling, and the
  click went nowhere (a rect above the window also counted as visible until the helper
  clipped it to the screen). Items of an open combo list are clicked with
  `click_accesskit()` (the list scrolls on its own), which leaves the list open: close it
  on its combo before the next click.
- **A truncating `ComboBox` sizes its text to the space *available*, not to its
  `.width()`.** With a long selected name it grew to the panel's edge and pushed the
  button after it out of the window (`layout_audit` caught it). Put such a combo in
  `theme::fixed_width(ui, w, ..)`. Don't add `widget_info` to a `Slider`'s response: it is
  the union of the track and its value box, so the audit sees them overlap.
- **A row that runs past its panel's edge widens the panel for the rows below it.** egui
  grows a `Ui`'s width to what its children took, so a row that reserved a guessed width
  for its buttons (3 px short) pushed every later row's buttons a little further right,
  and with six recent projects the launcher's card ran into the next column. The audit
  missed it (no two widgets overlapped). Reserve what the buttons measured on the last
  frame (`launcher.rs`'s `recent buttons`), or lay them out from the right edge; test a
  list with as many rows as a person has.
- Impostors in the views: `DrawItem::lod_from`/`lod_at` give a `LodPick`; an impostor
  draws through `Impostor::draw` (a billboard). The N64 Game view uploads the N64 atlas
  (`Project::upload_platform_sprites`) so its regions match the N64 table.
- **The Game view resolves its own platform** (`App::resolved_game`, `viewport::target_of`):
  the Scene view, picking and the Inspector use the PC resolve.

- **The Game view's budget panel sizes itself to its longest line** (`budget::hud_width`:
  at least 210 px, never past the view; 2026-10-17). Platform lines that name a reason
  (`3DS … · 22 flat shading`, `PC GPU … · 3 skinned mesh`) were cut at 210 px.
