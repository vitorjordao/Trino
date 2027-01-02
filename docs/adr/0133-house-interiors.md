# ADR 0133: a house with an interior

Status: accepted (issues #360, #377, epic #381).

## Context

Portals and cells (issue #56) hid rooms from each other, but a house in a
street could not be built: a portal had no state, the outside was no cell (a
camera there saw everything), a turned house got the box around it, and a
room started loading when its doorway came into view, so a door could open on
nothing. A prefab with two rooms placed twice joined both doors to the first
house (#360).

## Decisions

### Names (#360)

A portal's `a` and `b` are looked for in its own prefab instance first, then
in the instances around it, then in the whole scene. A name that fits two
cells at the level where it is found joins the first and is a **note**
(`Resolved::notes`), which `scene check` and the Problems tab show as a
warning. It is not a `Resolved::warnings` entry: a bake fails on the first of
those, and scenes that baked before must bake. The same note is given when a bare
name finds no cell in its own instance and joins one inside another instance
(a room taken out of one house by an override is not silently the neighbour's).
A name that is a cell's whole path is never a note.

### Core

- `VisVolume` keeps `Cell` and `Portal`, and gains `Room` and `Opening`, the
  same with `VisFlags` (turned, exterior, shut, stand-in). It stays 16 bytes.
  A scene that uses none of them holds the old variants and the old bytes.
- A turned volume keeps half extents along its own axes; its turn is read from
  the node's matrix (`vis::turn_of`), so nothing new is stored per node. Only a
  turn about Y counts; by a multiple of 90 degrees the world box is exact and
  the old variant is kept. A tilted cell keeps the enclosing box and is a note.
- **The exterior is a cell.** With one, everything in no cell belongs to it, it
  holds every point no other cell holds, and a portal names it like any cell.
  So the street is seen from inside only through a doorway. Without one,
  nothing changes: a camera outside every cell sees everything. Runtime
  entities in no cell always draw. With an exterior, an eye in an open portal's box
  that no room holds (the gap of a wall) starts from both of the portal's cells,
  a doorway nearer than the near plane is not behind the camera, and a search out
  of room answers what open portals lead to, never a shut room. A level without an
  exterior keeps the old answers bit for bit.
- **A portal has a state**, `Cells::set_open`: 0 shuts it (nothing is seen or
  reached through it), anything more shows the whole doorway. The door's model
  is what hides the rest of it.
- `Cells::neighbors_near` adds the rooms behind the shut portals the eye is
  within `preload` of; `CellGroups::stream_at` loads them. A level starts with
  8 m on every portal. The exterior in view loads only the rooms behind the
  portals the eye is near (and the rooms it sees), so the street does not load
  every house with a window: a level with an exterior streams with `stream_at`.
- `trino_core::Door` joins the state to the game's hinge. Asked to open, it
  stays shut until both of its rooms are loaded, at most `limit` seconds; then
  it opens covered, says so once and logs it. The game asks within the preload
  distance: the streamer is what loads the rooms.
- **`Door::update` is presentation.** It follows this machine's loading, so the
  frame a door starts to move differs between machines. A door a game simulates
  uses `Door::step(dt, delay, ..)`, which never reads the groups, and asks
  `Door::cover` what to draw. `covered` is never hashed.
- `CellEnv` is what a room changes of the light and fog (a plain `Fog`,
  `Fog::NONE` for none: a float behind an `Option` traps on the N64); `Cells::crossing` and
  `vis::blend_env` blend two of them across a doorway. It has no state: where
  the eye is says how far across it is.

### Format

- Scene v18 / prefab v15 (with the rest of epic #381): `Cell(exterior,
  environment)`, `Portal(open, preload, limit, stand_in)`, all left out when
  they are the default.
- **TSCN v22** adds a **chunk directory**: 8 environment bytes pointing at
  `(tag, offset, length)` records in the data table. Later tables of the epic
  are chunks, not new environment bytes or new pointers. v22 also puts the
  volume's flags in the high nibble of its kind byte, and adds the chunks
  `DOOR` and `CENV`. A scene with no flag, door or cell environment is not v22.
- A **door** is a portal that says `open: false`, `stand_in`, `preload` or
  `limit`: those are what the exported `DOORS`, the `DOOR` chunk and
  `BakedScene::doors` list.
- A **stand-in** is the game's to show while its door waits: `draw_nodes` skips it and
  `Entity::from_node` spawns it hidden.
- **Leaves** are the game's. An entity tagged `leaf:<portal name>` belongs to the
  nearest door of that name (`Resolved::leaf_of`), and the tools hide it while they
  show the door open: the scene player (`TRINO_SCENE`: a door opens within 2.5 m of
  the camera, A toggles the nearest) and the editor (View, Preview doors open; a
  portal's Preview open). Neither waits for loading: everything is loaded there.

### The shell

A point in no box is the street's, and a portal's box starts the search from both of
its cells. The wall beside a doorway is in neither, so adjoining rooms' boxes meet
inside the wall: in a level with an exterior `scene check` refuses two rooms a portal
joins whose boxes are more than 1 cm apart, and a portal that stops short of a room it
joins. It warns of a room that stops short of the outer face of its doorway to the
street. The street's models inside a room are warned of only past the wall's thickness
(what that doorway spans), so the shell of a house says nothing. Seeding the search from rooms near the eye instead was not done: it would draw
rooms through a wall from the street.

### The budget

`assets check` and `assets report` take a level with an exterior one house at a
time (`groups::scene_loads`): the street's groups and that house's, where a house
is the rooms joined without passing the street. Added to it: every house whose
door onto the street starts open, and every house whose shut door can be
preloaded from where this one's can. A door a game leaves open behind the player
is not counted. A level without an exterior is budgeted with everything at once,
as before.

### Light at a shut door

With one sun map, a caster thinner than about two of its texels leaks
at its foot: the floor just behind it is looked up off its surface and with a
bias, and both grow with the texel. The texel grows with the shadow distance.
Measured on the PC with a 5 cm leaf, a doorway and `ShadowSettings::DEFAULT`
otherwise (640x480, both T&L paths; `crates/platform-pc/tests/door_light.rs`):

| Shadow distance | Pixels of sun at the foot of the shut leaf |
|---|---|
| 12 m | 0 |
| 20 m | 37 |
| 40 m | 369 |
| 60 m | 1023 |

A lamp's own map does not leak at any of these, and **three cascades
(`ShadowSettings::cascades`, ADR 0135) hold the leaf at 60 m**: the near map's
texel is small enough (0 of 307 200 pixels past 3/255, worst 2/255, both T&L
paths). `door_light.rs` holds both the one map at 12 m and the three at 60 m.

So, where there is still one map (the default of 1, and the Low preset's cap):

- A room takes its light from its lamps, and the game lowers the sun while the
  eye is in the room and the door is shut (`Door::amount` is the factor).
  `examples/old-street` does this.
- Where the sun must be right at the doorway, the shadow distance stays near
  (12 m holds the leaf above).

A thicker leaf only moves the numbers of one map (8 cm still leaks at 40 m).

### What stays the game's

- **A body in the way.** A `Door` has no leaf and no collider, and asked to shut it
  shuts. A game whose leaf is solid asks its physics what is in the doorway (a
  trigger there, or an overlap of the leaf's box) and does not ask it to shut, or
  asks it to open again.
- **Sounds** know nothing of cells: a sound in a shut room is heard in the street by
  distance alone. A game turns it down (or does not play it) from
  `Cells::cell_of` of the listener and of the source, and from `Cells::open`.
- **Lamps** of a cell that is not drawn are dark. A lamp of a cell that is drawn
  lights all within its reach, through walls too: keep a room's lamps' radius inside
  the room.
- **Physics per cell.** A game that gives `CellWorld` the cells it has loaded or
  draws also ORs in `CellWorld::cells_under` of every body, street characters
  included: indoors behind a shut door the street is neither, and who walks there
  would fall.

## Cost

**In a browser** (2027-01-02, Chromium 153, WebGL2 over ANGLE's Vulkan on a Radeon Renoir iGPU, 1920 × 1080, the
GPU time of each frame by a timer query, off and on alternated in one page over four rounds of
40 frames. The GPU clock was not pinned (400 to 1600 MHz sampled).) The old street with every cell drawn (portal culling off) takes
0.6 ms more at the street camera and 0.2 ms at the open door, at Medium.

## Consequences

- A scene from before bakes the same bytes and draws the same pixels.
- A level still holds 64 cells. A house placed many times takes one cell each.
