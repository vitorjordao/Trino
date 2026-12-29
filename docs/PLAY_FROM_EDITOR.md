# Playing a game from the editor

The editor's **Play the game here** runs a project's own game on the scene that is open, from a chosen
point, and tells it when a file is saved. This page is the whole contract: what a game does to take part,
and what is underneath for a host that is not `trino-runner-pc`. The decisions are in
[ADR 0100](adr/0100-play-the-game-on-the-open-scene.md).

**All of it is optional.** A game that does nothing here starts and runs as it always did. Nothing on this
page needs the engine's baked scenes: everything is plain data (a name, a file, a position, an angle).

## In the editor

The arrow beside **Play** picks what the button (and Ctrl+P) runs; the choice is kept per project.

| Choice | Runs |
|---|---|
| Play here (Ctrl+Shift+P) | the engine's sample runtime on the scene, in the Game view, unsaved edits included |
| Play this scene | the scene in the engine's scene player, in its own window |
| **Play the game here** | the project's game, asked to open the open scene |
| Play the game | the project's game from its own beginning |

**Start the game at** picks the point: the scene's own start, the Scene view's focus, or the selected
entity. What is open is saved first. **Pause** (F9) and **Step** (F10) act on Play here, and on a game that
takes them.

## In the game

`Platform::play_link` gives the game the link, or `None` when there is none: a shipped package, a console,
the Web, a recording being made or played, online play. The game keeps two things of its own, whether it
asked already and how it opens a level:

```rust
fn update_with(&mut self, platform: &mut dyn Platform, input: &InputState,
               audio: &mut dyn Audio, dt: f32) {
    let mut dt = dt;
    if let Some(link) = platform.play_link() {
        if !self.asked {
            self.asked = true;
            if let Some(start) = link.start() {
                // Your own loader: by name, or from the file.
                self.open_level(start.scene, start.file);
                if let Some(at) = start.at {
                    self.player.stand_at(at.pos, at.yaw);
                }
            }
        }
        while let Some(file) = link.next_change() {
            // `levels/harbor.bin`, `scenes/harbor.scene.ron`, ...
            self.reload |= file == self.level_file;
        }
        match link.clock(dt) {
            Some(step) => dt = step,
            None => return, // paused: `render` draws the same frame again
        }
    }
    self.simulate(input, audio, dt);
}
```

`link.start()`, the same all through the run:

| Field | What it is |
|---|---|
| `scene` | the logical path: the manifest's name for the scene (`scenes/harbor`), else its file without `.scene.ron` |
| `file` | the file, from the project's folder, `/` between folders (`scenes/harbor.scene.ron`) |
| `at` | `None`: where the scene starts by itself. Else `pos` (world units: where the player stands) and `yaw` (radians about Y, 0 faces +Z, a quarter turn faces +X; `at.forward()` is the direction) |
| `entity` | the entity the point was taken from, by its names from the root (`town/gate/door`) |

- **A game that draws the engine's scenes** reads `platform.blob(BlobId::from_path(start.scene))`: the bytes
  are there even when the manifest does not list the scene.
- **A game with its own levels** maps `start.scene` or `start.file` to its own, however it names them.
- **`link.next_change()`** gives each file that changed on disk, once, oldest first. By then what the engine
  bakes of it is baked and `Platform::blob` has the new bytes. It covers `assets/`, `scenes/`, `prefabs/`,
  `ui/` and the folder of the scene the game was asked to open, wherever the project keeps it; the desktop
  crate names others: `config.watch = vec!["levels".into()]` (`RunConfig::watch`), folders that exist when
  the game starts. One may be a link, out of the project too: its files have the name the project gave the
  folder (`levels/harbor.bin`). A scene that lies in the project's own folder, in none of its folders, is
  not followed (the build is in there too), and the run says so when it starts. A level in several files
  ([ADR 0105](adr/0105-levels-in-several-files.md)) has another name for each: a save of
  `scenes/valley/north.scene.ron` is a change of the level `scenes/valley.scene.ron`, whose bytes are new too.
- **`link.clock(dt)`** is opting in to Pause and Step: the editor offers them from the first call on. It
  answers `Some(dt)` while the game runs, `Some(1.0 / 60.0)` for the one update of a Step and `None` while it
  is held. Reload before asking, and a scene saved during a pause shows at once.

The `showcase` project template takes part: `game/src/play.rs`.

## A bake of the project's own

A game whose levels come out of its own tool has the editor run it after each save of a scene or prefab,
in `trino.toml`:

```toml
[editor]
after_save = ["cargo", "run", "-p", "bake-levels", "--", "{files}"]
```

- It is a program and its arguments, one by one: no shell reads them. `{files}` becomes the saved files, one
  argument each; `TRINO_SAVED` has them too, one per line. It runs in the project's folder.
- It runs when a person saves, never when a project opens. One at a time: saves during a run go together to
  one more. Its output, and why it failed, are in the Console.
- **Play waits for it, and does not start when it fails**, is stopped or can't start: the game would open on
  the level as it was. The Console says for which files; pressing Play again starts with what is there. A
  file is made once a run that was told of it succeeds: a command that makes everything whatever it is told
  is asked for that press too, when its failure was mended by saving another file.
- **The first time, the Console comes forward with the command and an Allow button**, and nothing runs until
  it is pressed (Play starts meanwhile, without the command): a project's file does not get to run a program
  because somebody opened it. The answer is kept in the user's configuration folder for that folder and that
  exact command; File › Run the Project's Command After a Save takes it back, in every editor that is open.
- One that hangs: File › Stop the Command. The editor says so when a save has waited for it.
- **What it leaves running ends with it** (a helper started with `&`), on Linux and macOS, once the output
  is read to its end or was quiet for a second: then the Console says that lines may be missing. A helper
  started with its output elsewhere (`> /dev/null 2>&1 &`) costs no wait. A program that
  leaves its process group, as a daemon does, lives on. Windows has no such group: there Stop ends the
  command and what it started, but a helper outlives a command that ended by itself. On every system, an
  editor that is killed from outside leaves such helpers running.
- Closing the window waits for it, and then closes also when it failed: the reason is not seen.
- The Console shows some 120 lines a second of a program's output, and its error lines besides; it counts
  the rest. A line is cut at 16 KB.
- Write the tool's output in a folder the game watches, and the running game is told when it is ready.

## For another host

A game with a desktop host of its own gets the same as environment variables. Read them, or build the link
with `trino_platform_pc::play_link` (`PlayRequest::from_vars`, `HostedPlayLink`, `Control`).

| Variable | Value |
|---|---|
| `TRINO_PLAY_SCENE` | `start.scene` |
| `TRINO_PLAY_FILE` | `start.file` |
| `TRINO_PLAY_AT` | `x,y,z`; missing: where the scene starts by itself |
| `TRINO_PLAY_YAW` | degrees about Y, as an entity's rotation |
| `TRINO_PLAY_ENTITY` | `start.entity` |
| `TRINO_PLAY_CONTROL` | the absolute path of a text file, below |

They work without the editor too: `TRINO_PLAY_SCENE=scenes/harbor TRINO_PLAY_AT=0,1,4 cargo run -p my-game-pc`.

The control file has two lines and is replaced whole:

```text
pause 1
step 3
```

`step` counts every Step since the run started: take the difference from the last one read, one update
each. A host that takes them prints the line `TRINO_PLAY_CONTROLS: pause step` on stdout, once, when it
starts to; the buttons are off until then. A file that is missing or does not read keeps the last state.

The changes come from the host's own watcher, not from the editor, so they also work with a text editor:
`trino_asset_pipeline::watch::watch_project` is the one the runner uses.
