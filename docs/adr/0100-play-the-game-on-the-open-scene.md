# ADR 0100: the editor plays the project's game on the open scene

Status: accepted (December 2026). Issue #328. The contract as a page: [PLAY_FROM_EDITOR.md](../PLAY_FROM_EDITOR.md).

## Context

- Play here runs the engine's sample runtime on the open scene, inside the editor. Play the game runs the
  project's own crate, from its own beginning. Nothing ran the project's game on what the person was editing.
- A game may read its levels with its own code: a format of its own, baked by its own tool. What the editor
  says to it cannot assume the engine's baked scenes.
- A game depends only on `trino-core` (and `trino-game-api`). It never sees the editor, the runner or a file
  watcher.
- The editor and a running game both watch the project and bake into the same folder.

## Decisions

### 1. One optional service, `Platform::play_link`

`trino_core::PlayLink` has the start (scene, file, point, entity), the files that changed and the clock with
Pause and Step. `Platform::play_link` returns it, `None` by default: one method with a body, so no platform
and no game has to change, and `GAME_API_VERSION` stays.

- **Plain data.** A logical path, a file, a position, an angle, a name. The engine's own scenes are a
  convenience on top: their baked bytes are in `Platform::blob`, also for a scene the manifest does not list.
- **The game pulls.** It asks when it is ready, and what it does not ask for does not happen to it. A
  callback on `Game` would have been a new method on every game's trait for what only a development run has.
- **`clock` is the opt-in.** A game that takes Pause has to stop its own simulation: the runner cannot do it
  by skipping updates, because a game does more than simulate in one (menus, the network, its loading). So
  the runner always updates, and the game that asks for its time gets none. The editor learns of it from the
  first call, and offers no button that would do nothing.
- **No link where frames are somebody else's**: a recording made or played, online play. A pause or a reload
  in the middle would make it another run. The crash report's own tail of input leaves held frames out.
- A shipped package has none.

### 2. Variables for the start, a file for Pause and Step

The start is six `TRINO_PLAY_*` variables, as every other setting of a run is (`TRINO_SIM`, `TRINO_SCENE`).
`TRINO_SCENE` keeps its meaning, the engine's scene player's.

Pause and Step need a way in while the game runs. The editor writes a two-line file and the runner reads it
before each update. Not the standard input: the editor gives a game an empty one, and a game that reads it
would behave differently. Not a socket: a port to pick, a permission on some systems, and nothing here needs
its speed. The file is replaced by a rename, so it is read whole; the count of Steps only grows, so none is
lost or taken twice. The answer (this game takes them) is a line on the standard output, which the editor
already reads.

The engine's scene player and its `castle64` demo have a loop of their own and do not read the variables.

### 3. The host's watcher says which files changed

The runner already watched and baked. It now also names the files, whether the bake reads them, fails on them
or does not know them, and only once the new bytes are in place. The project names folders of its own
(`RunConfig::watch`). It works with any text editor, not only with this one.

**Two watchers, one folder.** The bake reported "changed" for what it wrote itself. With the editor and the
game baking the same save into `target/assets/pc`, whoever came second wrote nothing, reported nothing and
did not reload: the running game followed the editor or not by luck. Each watcher now compares the baked
files with what it last saw. And the two take turns at baking into the folder (a lock beside it, which the
system lets go with the program that held it), so neither bake builds on what the other has half done. A game
*loading* from the folder takes no turn, since a bake can last longer than a frame: each baked file is written
beside its place and put there by a rename, so a load reads the old file or the new one, whole (on Windows,
where the system refuses the rename, it is written in place). One that can't be written at all, on a full
disk, fails the bake and the old one stays. The new file has the old one's permissions, and whoever baked it
as its owner. A load may read one file of a bake and not the next yet; the event at the end of that bake has
it load them again.

### 4. What the Play button does is the person's choice for the project

Kept in `target/editor/play.txt`, beside the last open scene: the place for what one person does in one
project, never committed. A scripted run neither reads nor writes it. A project with a game starts on **Play
the game here**: a game that ignores the link starts exactly as it did.

### 5. A command after a save, and who may start it

`[editor] after_save` in `trino.toml` names the project's own bake. The editor runs it beside itself, one at a
time per project; what is saved during a run goes to one more. Play and closing the editor wait for it: a game
started on a half-made level, or a tool killed in the middle of a write, is worse than a moment's wait.
When it fails, Play does not start: the game would open on the last level that was made, and look as if the
edit had done nothing. It says so once, and the next press starts it (a broken level must not keep a person
from playing the others). A file counts as made when a run that was told of it succeeds, through `{files}` or
`TRINO_SAVED`: the editor cannot tell a command that makes everything each time from one that makes what it
is told. The first kind costs a press too many when a failure is mended by saving another file; taken for the
second, a level would open as it was without a word.

Its output has a bound, as every program's that the editor runs: what no frame has shown yet is kept up to a
number of lines and bytes, the rest is counted. The thread that reads never waits, so a program that prints a
lot is never held by its own output. What a command leaves running is ended with it: at every save there would
be one more. Not at once: a script may pass its output through a program of its own (`exec > >(tee
bake.log)`), which has the last lines, and the reason of a failure, when the script is gone. So the group is
ended when the pipes close, or when nothing came through them for a second (ten seconds in all, for a helper
that never stops printing), and then the Console says that lines may be missing. That goes by the process
group, so not on Windows, where the standard library has no job object and one would be a new dependency.
Play's game is not treated so when it ends by itself: it may have opened the person's browser.

It is a list of words, not a line for a shell: the same on every system, and a scene's name cannot become a
second command.

**A project file that starts a program needs the person's word.** Until now the editor ran a project's code in
one way: the person pressed Play (or Run in Browser, or a package button). Opening a project runs nothing of
it. A command after a save would break that rule quietly: whoever opens a downloaded project to look at it and
presses Ctrl+S would run whatever its author wrote. So:

- the first save shows the command in the Console, which comes forward, with an Allow button, and runs
  nothing until it is pressed. A character that would hide or turn around part of the line is spelled out, and
  a long command is in a box that shows its beginning and says how long it is;
- the answers are one file for all the person's editors, read again before each run and changed under a lock:
  one taken back in an editor does not run, nor come back, in another;
- the answer is for that folder and that exact command: when `trino.toml` changes it, the editor asks again;
- it is kept in the user's configuration folder, never in the project. In the project it could be shipped
  already given;
- File › Run the Project's Command After a Save shows it and takes it back.

What it does not protect from: an allowed `cargo run -p bake` runs what that crate says tomorrow, as Play does.
Allowing a command is trusting the project, and the question says so.

Asking at every save was rejected (people learn to press it), and so was a trust setting for the whole
project: there is one command to trust, and it can be shown.

**Limit.** A window that was closed while the command runs closes by itself when it ends, also when it fails:
the reason is in a Console that nobody sees any more, and the next session does not know of it.

## Costs

A platform has one more entry in its table and a function that answers `None`. The engine's own builds,
the commit before against this one:

| Build | Before | After |
|---|---|---|
| N64 demo, code and data in the ELF | 2,001,716 | 2,001,756 (+40 bytes; the ROM file is the same size) |
| N64 football demo, the same | 1,918,468 | 1,918,524 (+56 bytes) |
| 3DS demo, `.3dsx` | 1,924,728 | 1,924,760 (+32 bytes) |
| Web demo, release `.wasm` before `wasm-bindgen` | 11,506,714 | 11,507,293 (+579 bytes) |

The N64's stack in its self-test and the hot block stay as they were. On the PC a run with the link reads one
small file before each update, and only when the editor named one.
