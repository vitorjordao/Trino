# ADR 0107: an effect and a camera on an entity

Status: accepted (December 2026). Issue #339. Scenes v15, prefabs v13, TSCN v19.

## Context

A particle effect is an asset (`assets/shared/particles/*.particles.ron`, a `TPFX` blob on every
target) and `ParticleSystem` plays one, but nothing in a scene could say "a fire burns here": every game
kept a table of positions in code, beside a level that somebody else edits. A scene has one camera, its
environment's; a second view (a shot of the boss door, the seat by the fire) had no place either.

## Decisions

### 1. Two components

```ron
(name: "flames", particles: Some((effect: "particles/campfire"))),
(name: "signal", particles: Some((effect: "particles/smoke", playing: false))),
(name: "seat", camera: Some((fov: 65.0, near: 0.1, far: Some(40.0)))),
```

- **`particles`** plays an effect at the entity's origin. The effect's direction turns with the entity;
  the entity's scale does not change it, as it does not change a lamp's reach (ADR 0088): the numbers of
  an effect are metres of the world, and the same effect looks the same wherever it is put. `playing: false`
  waits for the game.
- **`camera`** looks along the entity's +Z with its +Y up, like a spot light and like everything the engine
  calls forward. `fov` is vertical, in degrees. `near` is `Camera3::near`, with its limits. `far` is new.

What "the scale changes nothing" means for a direction, of both (`Mat34::turned_axes`): each axis of the
matrix counts for where it points and not for how long it is, so a tall box does not bend its smoke.

- An axis scaled to 0 is put back, square to the other two: a sign made flat still has a front.
- **A mirror does not turn it over.** Smoke goes up from a torch mirrored to the other side of a door, or
  upside down (`scale: (1, -1, 1)`), and goes down from one that is turned on its head. The baked node has
  only its matrix, and a matrix says that it mirrors but not along what: `(1, -1, 1)` is, number by number,
  `(-1, 1, 1)` turned half around Z. So it is read as a mirror along X or along Y, the one that leaves the
  entity turned the least, and X where they are even. What that gets wrong: an entity mirrored along X *and*
  rolled past a quarter turn, whose smoke goes to the other side. One mirrored along Z reads as mirrored along
  X and turned around, so its +Z points where the picture shows it.

Prefab parts have both, like any other component, and `platforms: (n64: Some((disabled: true)))` leaves
the entity out with what it carries. The caps per platform of an effect stay in its own file, where they
were.

### 2. `far` leaves out what lies past it, whole

The engine has no far plane: the depth of every backend is made for an endless one, and a plane that cut
through a hill would show its inside. So `far` is a rule about what is drawn, not a clip:
`SceneCamera::reaches(matrix, center, radius)` is whether a ball is at least partly in reach along the
view, and a walker skips what is not. The scene player and `scene shot --camera` do it with the model's
bounds, and so does the editor through a camera (§6). A game that wants its far things to fade has
the fog. A game does it itself, since it owns the loop that draws.

A `far` that is no distance ahead (0, negative, not a finite number) is no end: nothing is left out, and
`scene check` says that. One within `near` shows only a model that reaches from one to the other, and it
says that.

### 3. Tables beside the nodes, and nothing in them

`SceneNode` and `Entity` do not change: not even the two bytes a light took. Few nodes have an effect or a
camera, a game reads them when a level starts and not per draw, and there is no padding left to spend
twice. The two tables are `EFFECTS` and `CAMERAS` in exported code and two sections of the TSCN
(`BakedScene::{effects, cameras}`), one type for both, `SceneTable`: ascending by node, `iter()` for all of
them, `of(node)` a binary search.

**TSCN v19** is written only for a scene that has one of them on that platform: v16's layout plus 16 bytes at
the end of the environment (each section's offset and length), then `u32 count` and 12 bytes an effect, 16 a
camera. Any other scene keeps its version and its bytes, in files (v15 only for a scene that uses them),
in bakes and in exported code, where the tables are not even named. `validate_tables` refuses a damaged
section; reading one gives an empty table, never a wrong place in memory.

### 4. Who plays them

`EffectPlayer<S, N>` in the core holds `S` systems of up to `N` particles in fixed arrays, no allocation:

```rust
let refused = self.fires.update(dt, quality.particle_scale, sources);
self.fires.draw(r);
```

A source is an id, an effect, a matrix and whether it plays. A source keeps its system while it is there. One
that stops, or whose entity is gone, lets the particles in the air finish and then frees its place; with no
place left a new one is counted in what `update` returns and starts when there is. Each id has its own
random stream, so two fires side by side do not beat as one. The console pays for it only when its game
calls it, like `LightPicker`.

**More sources than places.** The places are for the first `S` of the list that play, so a game offers the
nearest first. One that holds a place and comes after `S` others for half a second in a row
(`EffectPlayer::PATIENCE`) gives birth to no more; when its last particle is gone, the first that waits has
the place.

- The particles finish and are not dropped: a fire that vanishes at the edge of the picture is seen, and
  one that starts a second later is not. The wait is bounded, by the patience and one life of a particle.
- The half second is what keeps two sources at one distance from taking turns: each time one comes back
  among the first `S` its count starts again, so a list that changes order every frame changes nothing. It
  adds up `dt`, as the particles do, so every target gives the same picture for the same steps.
- Fading by weight, as lamps do (ADR 0088), was the other way. An effect fades by itself once it gives birth
  to no more.

`trino_asset_pipeline::particles::EffectPlayback` is the same thing for tools: any number of effects
from the project's files, the 64 nearest to the eye of those that play something. The scene player and
`scene shot` use it.

### 5. What the tools do

- The scene player (`TRINO_SCENE`) plays the effects, and **Select** goes through the scene's cameras and
  back to the one that orbits. It reads the effects again when the manifest changes, or any file the manifest
  has for one.
- `cargo xtask scene shot <scene> --camera <entity>` draws the scene through one of them; the name can be
  the end of its path. A name that could be two cameras is refused with both; two siblings of one name are
  told apart by nothing, so it asks for another name. Effects have played for two seconds in the picture.
- `scene check` names an effect that is not a `particles/` path, one the manifest does not declare, and a
  camera's number out of its range. None of them depends on the platform, so each is said once and by what
  the file says: of an entity that only the Web has, of a hidden one, of a prefab no scene uses. A mistake in
  a prefab is said of its file and of each scene that has it. An effect in no asset group the scene loads is
  said where a model or a sprite is (`assets check`, the editor's Requires).

### 6. In the editor

- **The effects play in the views**, both of them, as many particles as the console the view shows has.
  View › Preview particle effects, and the toolbar's button, hold them back; they stop with the
  animations. One that waits for the game (`playing: false`) is not shown playing: the view shows what the
  level starts with. A view asks for frames only while an effect plays or has particles in the air: a scene
  that has none, or only ones that wait or that the project lacks, is drawn once and left. In a scene of
  10,000 entities (test build, UI thread, the least of 20 frames) one effect that waits took an idle frame
  of the Scene view from 1.7 to 4.7 ms, with a picture each; it takes 2.3 ms now and draws none.
- **Play here plays them**, as many as the platform and the quality preset give, over the scene and under
  the game's text: those that play from the start, by the game's clock, where their entity is now. One
  whose entity is gone or hidden gives birth to no more. They are the tools' `EffectPlayback` (an
  `EffectPlayer` for each entity) beside the game and no part of its state, so a recording is the same with
  them and without. A replay taken to another moment starts them over there. One that waits is never
  started: that is the game's own code, and Play here runs the engine's scene runtime.
- **The Scene view looks through a camera** (Look through, in the Inspector and in the command palette):
  its field of view, near plane, roll and `far`, the scene's own fog, no grid. It is a place the view
  stands in, not a mode with controls of its own: the view's camera is put beside it on each frame, so an
  edit of the entity, or its undo, moves the picture, and the first orbit, pan, zoom or flight goes on from
  there as the view's own. The bar's X and Stop looking through go back to the view as it was before,
  near-orthographic if it was; another scene, or a prefab opened, does the same first. Nothing done to the
  view edits the camera; Align With View does, when asked, and gives another entity the camera's place and
  roll. On the camera itself it has nothing to do. What the picture leaves out (past `far`, in a room not
  seen) a click or a box does not select either, and a wireframe has no lines of it.
- **The view goes where its camera goes.** A path in the tree is no name: a rename, another parent, a copy or
  a deletion before it, an undo, all of them move it. `Doc::sync` already makes a patch of every edit, so the
  path followed (`Doc::follow`) is carried through that patch (`changes::carry`), whoever made the edit: a
  command needs nothing for it. An edit does not say what it moved, so the entity is known by what it is.
  Where that does not tell, the view stays where it is, is its own again, and the Console says why. It is
  never through another camera. That is so for:
  - a camera that is deleted (undone, it is not looked through again), hidden, or without the component;
  - Unpack Prefab, which makes the instance's cameras other entities' own;
  - an edit that moves one of several alike in all but their place, when nothing says which one it was.

  Two entities equal in every field, place too, cannot be told apart; the picture is the same through both.
- **An instance of a prefab with several cameras**: each is in the command palette by its path. Look through in
  the Inspector and the small picture take the first.
- **The selected camera has a small picture** in the corner of the Scene view, of what it sees, and lines
  for the edges of a 16:9 picture (to `far`, or three metres of them when it has none). It is a render
  target (ADR 0046), drawn when the view is: no shadows, occlusion or post-processing in it. Look through
  has them. It is the game's picture in the wireframe and colliders views too. A view under 480x300 has no
  room for it.

A picture for every camera of the scene was left out: one more drawing of the whole scene each, for
pictures too small to judge. So was a panel of its own: the corner needs no layout.

### 6. In the editor

- **The effects play in the views**, both of them, as many particles as the console the view shows has.
  View › Preview particle effects, and the toolbar's button, hold them back; they stop with the
  animations. A scene that has none is still drawn once and left. One that waits for the game
  (`playing: false`) is not shown playing: the view shows what the level starts with.
- **The Scene view looks through a camera** (Look through, in the Inspector and in the command palette):
  its field of view, near plane, roll and `far`, the scene's own fog, no grid. It is a place the view
  stands in, not a mode with controls of its own: the view's camera is put beside it on each frame, so an
  edit of the entity, or its undo, moves the picture, and the first orbit, pan, zoom or flight goes on from
  there as the view's own. Nothing done to the view edits the camera; Align With View does, when asked.
- **The selected camera has a small picture** in the corner of the Scene view, of what it sees, and lines
  for the edges of a 16:9 picture (to `far`, or three metres of them when it has none). It is a render
  target (ADR 0046), drawn when the view is: no shadows, occlusion or post-processing in it. Look through
  has them.

A picture for every camera of the scene was left out: one more drawing of the whole scene each, for
pictures too small to judge. So was a panel of its own: the corner needs no layout.

## Consequences

- A project that exports scenes to code and has none of these changes nothing.
- `trino_scene::Entity` and `DrawItem` have two more fields: a tool that names every field of either ends
  its literal in `..`.
- A camera does not follow, blend or react: moving between two of them is the game's, as is choosing one.
