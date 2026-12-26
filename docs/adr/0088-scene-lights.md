# ADR 0088: lights a scene authors, and which of them a frame gets

Status: accepted (December 2026). Issue #176. Scenes v10, prefabs v8, TSCN v16.

## Context

`LocalLight` (ADR 0010) and `LightShadow` (ADR 0084) are what a game hands the renderer for a frame.
A scene had nowhere to put a lamp, so each game kept a table in code, and each wrote its own choice of
the nearest ones. A level has tens of lamps; a target evaluates `Caps::max_local_lights`: 8 on the PC
and the Web, 4 on the 3DS, 2 on the N64. A plain sort by distance swaps two lamps back and forth while
the camera stands on the line between them.

## Decisions

### 1. A component on the entity

```ron
(
    name: "moonbeam",
    transform: (pos: (-2.2, 4.6, -0.6), rot: (55.0, 45.0, 0.0)),
    light: Some((
        kind: Spot(inner: 16.0, outer: 24.0),   // half-angles, degrees; Point is the default
        color: (235, 240, 255),
        intensity: 2.5,
        radius: 11.0,
        shadow: Some((strength: 0.9)),
    )),
)
```

The light is at the entity's origin and a spot shines along its +Z, as the engine's forward does. Its
reach and strength are the world's: an entity's scale doesn't change them. The other fields have
defaults, so `light: Some(())` is a white lamp that reaches 6 m. `shadow` is ADR 0084's mark, with
its needs: `environment.linear_light`, the PC or the Web, and a `shadow` component on what casts, the
same one the sun's shadow takes. `scene check` says so when the first is missing, and names numbers
that light nothing.

An entity left out on a platform (`platforms`) takes its light with it. The light itself has no
variant per platform: the choice below already gives each one what it can draw.

### 2. Beside the nodes, not in them

`SceneNode` and `Entity` get one `u16`, in bytes that were padding: 1 + the light's index in the
scene's table, 0 for none. The table is `LIGHTS` in exported code and a section of the TSCN in a
baked scene (`BakedScene::lights`); both are `SceneLights`. Neither struct grew, which the N64 pays
per node and per slot.

**TSCN v16** is written only for a scene that has a light: v15's layout, eight bytes more at the end
of the environment for where the section is, then `u32 count` and 40 bytes a light, ascending by node;
and each node names its light in two bytes of its record that were reserved, so decoding a node looks
nothing up.
A scene without one keeps the version and the bytes it had, and readers still take v8 to v15.
`validate_lights` refuses a damaged section (a negative reach, an inner cone past the outer one and a node
that names another's light included); reading one gives no light, never a wrong place in memory.

### 3. One picker for every walker

`LightPicker` chooses each frame, from whatever sources it is given: `EntityStore::light_sources`
(where the entities are now), `node_lights` (nodes that don't move), `Resolved::light_sources` (tools).

```rust
let view = LightView::new(&camera, screen);
picker.pick(&view, r.caps(), dt, world.light_sources(level::LIGHTS, u64::MAX));
picker.apply(r); // set_local_lights + set_light_shadows
```

- **What matters most.** Strength × how bright the color looks × `r² / (d² + r²)`, `d` from the eye or
  from a point the game gives (`measured_from`: the character a camera follows).
- **What shows goes first.** A light that reaches nothing in the picture, or stands in a cell the camera
  doesn't see, ranks after every one that does, whatever they weigh. (A tenth of the weight was tried: a
  lamp 5 m behind the camera still took the place of one 23 m in front of it.)
- **Who is in stays.** Another takes its place only when it weighs 1.25 times as much (`margin`), among
  those that show and among those that don't: the margin never keeps a lamp out of the picture in the
  place of one in it. Equal weights go by id, so the order of the scene decides nothing.
- **Handovers fade.** The one that leaves goes out in 0.2 s (`fade`), then the next one comes in, in
  the same place of the list. A light that finds room starts at full strength. For those 0.2 s the
  frame has a light less: the alternative, one more than the target evaluates, doesn't exist.
- **The limit may move.** A game lowers `max_local_lights` for a flash of its own and raises it again.
  Lowered, only the weakest over it fade out, at the end of the list, which is longer than the limit
  until they are gone; raised, what comes into the places it opens fades in. The shadow maps do the
  same. `clear()` is for a cut of the camera, another level, a scene loaded again.
- **`apply` replaces.** The renderer holds one list, so a game with lights of its own hands over both as
  one, its own first (`scene_light`'s module docs have the code).
- **Gone is gone.** A light whose entity was despawned or hidden is dark in the same frame. An id is a
  slot and its generation, so an entity born in that slot is another light.
- **Shadows by the same rule**, among the lights already chosen: the heaviest marked ones get the
  maps, and a map changes hands once the shadow it held has faded.

The picker is presentation. It belongs beside the game's state, not in what it hashes.

### 4. Per group of draws

`set_local_lights` holds for the draws that follow it. A room or a character that wants lights of its own
keeps a picker of its own with `LightView::around(point)`, and applies it before its draws. The
renderer has no list per draw, and this needs none.

### 5. What the tools say

`cargo xtask scene budget <scene> --platform <p>` and the editor's budget: how many lights the scene
has there, how many a frame takes, which ones from this camera, which others in view stay dark, how many
draws on the screen they reach (by the renderer's own test, `light::reach_mask`) and what that costs: per pixel on the PC and the Web, per vertex on the CPU on the N64
(such a draw leaves the RSP, `RspReject::LocalLight`) and the 3DS. The estimate now counts those draws
where the console draws them.

### 6. The editor

GameObject › Light › Point light and Spot light, and Add component › Light. The Inspector edits every field;
the Scene view draws the reach of the selected light (three circles, or the cone cut where the light
ends, with the ring of its full strength) and marks every light. All are scene edits, so undo, prefabs
and copy as text work as for any other.

## The consoles

A ROM pays for the picker only when its game calls it: nothing in the engine does. `pick_shadows` isn't
compiled there, since no console draws a lamp's shadow.

Measured in ares on the engine's own test ROM (2026-12-26):

| | `main` | with this | and the `scene lights` step |
|---|---|---|---|
| Heap of the 4 MB console, bytes | 2 115 472 | 2 114 608 | 2 100 112 |
| Left at the tightest moment (at least 32 768) | 40 960 | 45 056 | 24 576 |
| Hot animation block (at most 16 384) | 16 300 | 16 296 | 16 296 |

- **The format costs every ROM 864 bytes:** the reader of the baked section and the light of each entity. The
  tightest moment moves in steps of 4 KB with how the blocks fall, so more room there than on `main` is luck of
  the layout, not a gain. The frames cost what they did, within what code layout moves.
- **A node names its light in its own bytes** because the other way was dearer. The first version looked the node
  up in the section by a binary search inside `BakedScene::node`: 2 176 bytes, and 36 864 left at the tightest
  moment. The same search out of line and optimized for size links 1 336 bytes more than reading the word.
- **A game that picks its lights pays about 6 KB** more, once. How long a choice takes was not measured.
- **The step stays out of the N64's test ROM.** With it both consoles pass every check of the lights, and then the
  4 MB one fails the guard on its free heap. `TRINO_N64_SCENE_LIGHTS=1 cargo xtask test n64 --expansion-pak
  on` links it. Every other target always runs it.

## Left out

- **A layer mask.** The issue allows one if the engine has light layers; it has none. Two pickers over two
  sets of entities (§4) do what a mask is used for.
- **More than two shadows**, or any on the consoles (ADR 0084).
- **Reading Unity's lights** in `unity import`: the export has them, the importer doesn't map them yet.
- **The cost of a spot's shadow on an integrated GPU**, still not measured (ADR 0084 › Measured).
