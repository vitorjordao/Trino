---
name: scene-authoring
description: Create or edit Trino scenes, prefabs, materials and fake objects as text (RON) — the same files the editor reads and writes, hot-reloaded both ways — then validate with `cargo xtask scene check` and ship to consoles with `cargo xtask scene export`. Use for "build a level/scene", "place objects", "make a prefab", "change a material", or any edit an AI does without clicking in the editor.
---

# scene-authoring (text-first)

Everything the editor authors is a human-readable text file. Edit them directly; a running
editor (and a running `TRINO_SCENE` player) reloads them live. Formats are documented in
`crates/scene/src/lib.rs` (versioned; old versions migrate on load).

| File | Logical path | Purpose |
|---|---|---|
| `scenes/<name>.scene.ron` | — | entity tree + environment |
| `prefabs/<name>.prefab.ron` | `prefabs/<name>` | reusable linked entity tree |
| `assets/materials/<name>.material.ron` | `materials/<name>` | surface (tint, shading, emissive and its strength, metal, gloss, sides, scroll, decal, wrap, order) |
| `assets/shared/models/proxies/<name>.prim.ron` + manifest | `models/<name>` | fake object (see `add-asset`) |

## Scene (v3)

```ron
(
    version: 3,
    name: "level-1",
    environment: (                        // optional, all fields defaulted
        clear: (132, 178, 226),
        camera: (eye: (9.0, 7.0, -13.0), target: (0.0, 1.0, 0.0), fov: 55.0),
        light: (dir: (0.45, -0.75, 0.48), color: (255, 244, 225), ambient: 0.42, ambient_color: (190, 210, 255)),
        // Optional (Bongo-Kart #181): a two-color ambient (ambient_color is then the sky's)
        // and a rim light. `ground_color` is bare: `(40, 30, 20)`, not `Some(...)`.
        // light: (.., ground_color: (60, 45, 30), rim: 0.5, rim_color: (200, 220, 255)),
        fog: Some((color: (132, 178, 226), near: 16.0, far: 42.0)),
        // Screen-space AO on the PC (consoles: bake `ao` into the models, add-asset).
        // Every field defaults: `ao: Some(())` works; `enabled: false` keeps the tuning.
        ao: Some((radius: 0.6, intensity: 1.2, bias: 0.025, quality: High)),  // Low|Medium|High = 8/16/32 samples
        // Shadows on every target (scene v7, ADR 0025): blobs on the N64, planar on the
        // 3DS, a map on the PC/Web. Every field defaults: `shadows: Some(())` works.
        shadows: Some((tier_max: Map, distance: 40.0, softness: 160, color: (0, 0, 0, 140), map_size: 0)),
        // Long views on the PC/Web (scene v18, ADR 0135): the map in cascades, sharp near
        // and reaching far. `cascades` 1..=4, or 0 for the player's quality preset (Low 1,
        // Medium 2, High 3, Ultra 4; the preset also caps a number). Default 1: one map.
        // shadows: Some((distance: 200.0, cascades: 0, cascade_split: 0.75)),
        // Stereo 3D on the 3DS top screen (ADR 0032; no version bump). Every field
        // defaults: `stereo: Some(())` works. Convergence = the view depth on the
        // screen's plane (put it on the player); separation ≈ convergence / 20.
        stereo: Some((enabled: true, max_separation: 0.06, convergence: 4.0, policy: Auto, budget_us: 16667)),
    ),
    entities: [
        (
            name: "crate-a",
            transform: (pos: (-3.0, 0.0, 2.0), rot: (0.0, 15.0, 0.0), scale: (1.0, 1.0, 1.0)),  // rot in DEGREES
            tags: ["breakable"],
            model: Some((path: "models/crate", material: Some("materials/wood"), tint: Some((255, 220, 200, 255)))),
        ),
        (
            name: "robot",
            model: Some((path: "models/robot", anim: Some((clip: "walk", speed: 1.0)))),
        ),
        (
            name: "tree-1",
            transform: (pos: (8.0, 0.0, 5.0), rot: (0.0, 10.0, 0.0), scale: (1.2, 1.2, 1.2)),
            prefab: Some((path: "prefabs/tree", overrides: [(target: "leaves", material: Some("materials/autumn"))])),
        ),
        (name: "spawn", transform: (pos: (0.0, 0.0, -6.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), tags: ["spawn"]),
        (name: "group", children: [ /* nested entities; transforms are parent-relative */ ]),
    ],
)
```

- World is Y-up meters. Sprites (`sprite: Some((path: "sprites/x"))`) are 2D screen-space:
  `pos.x/pos.y` are game pixels, rotation is `rot.z`.
- `visible: false` hides an entity and its children. Omitted fields take defaults.
- Entities with no model/sprite/prefab are **markers** (spawn points, triggers, waypoints):
  game code finds them by name or tag.
- v2 files load and save as v3 (v3 added `platforms`). Prefabs are v2 (v1 loads).
- **Stereo (issue #63):** `environment.stereo` reaches the game as codegen's `STEREO`
  (pass it to `set_stereo` right after `begin_frame`). TSCN carries none, so a baked
  scene's host sets it. `cargo xtask scene budget <scene> --platform 3ds --stereo`
  prints both eyes' cost. The editor's Game view (3DS) previews it as an anaglyph or
  side by side with a simulated 3D slider.
- **Asset groups (scene v6, issue #56, ADR 0022):** `requires: ["boot", "level1"]` (the
  default is `["boot"]`, omitted when so) names the groups the scene needs loaded, and a
  cell can stream its own: `vis: Some(Cell(size: (8.0, 4.0, 8.0), groups: ["cellar"]))`.
  The game loads `REQUIRES` (codegen) before the scene and lets `trino_core::CellGroups`
  (`Resolved::cell_streamer`) keep the cells in view, and a doorway further, loaded.
  `cargo xtask assets check` fails when a scene draws an asset none of its groups load
  (`cargo xtask assets group <asset> <group>` moves it), and checks each tier's RAM.
  Versions 1–5 migrate to 6 on save. The `TRINO_SCENE` player loads them too, and its
  cells' as its camera sees them.

### A level in several files: `parts` (scene v17, issue #337, ADR 0105)

```ron
(version: 17, name: "valley", parts: ["valley/north", "valley/river"], entities: [ .. ])
```

Each part is a scene file in the level's folder or below it (`scenes/valley/north.scene.ron`), written like
any other. The level has its own entities, then each part's; the environment is the level's. References
cross the files by name path (`Entity("yard/lever")`), so root names that are referred to are unique in the
level. Bake, export and play the level's file; `cargo xtask scene check` checks a level whole, whichever of its
files it is given, and names the level when a part is in several. A part has no parts of its own. While the
level's own file does not parse, its parts are not checked (its error says so): mend that first.

A console that cannot hold the level in RAM loads it in pieces: declare the parts in the manifest
(`[scenes.valley_north]`) and leave the level out. `cargo xtask assets check` then holds each part to the budget
(its row for the level says `loaded in pieces`); a level declared too, or with no declared part, is held to it whole.
Declare every part then: one declared part is enough for the level to be in pieces, and the others are held to no
budget. `assets check` names them in a `note:`.

## Modular kits: `kits/<name>.kit.ron` (issue #370, ADR 0126)

A kit names parts that snap into levels. A scene places them as ordinary prefab instances.

```ron
(
    footprint: (3.0, 3.0, 3.0), snap: 1.5, foundation: 4.0,   // meters; `hide: 0.05`, `socket_grid: snap / 2`
    parts: [(name: "wall", kind: "wall", prefabs: ["prefabs/kit/wall_a"], cells: (1, 1, 1))],
    joins: [("wall.side", "wall.side"), ("wall.side", "corner.side"), ("wall.top", "roof.eave")],
    runs: [(name: "retaining_wall", segments: ["prefabs/kit/rw_a"], cap: "prefabs/kit/rw_cap",
            ends: "prefabs/kit/rw_end", max_turn: 12)],
)
```

Assembling as text:
- A part whose ends differ names two socket types (`snap.left`, `snap.right`); the one that
  closes a row (a verge) is declared `end_piece: true` and has one of the two only.
- A run's cap is exactly as long as its segments; its end starts where the run stops.
- A part's origin is the middle of its footprint's floor, so a level is built on the `snap` grid:
  with a 3 m footprint, walls in a row are at x = 0, 3, 6 and their ends at ±1.5 of each.
- `rot: (0, 90, 0)` turns a part; kits are built for quarter turns.
- Two parts meet where their sockets sit on each other. `cargo xtask kit check <kit> [--json]`
  says which borders do not match and which faces would z-fight.
- `cargo xtask kit stress <kit> --out sheet.png [--scene x.scene.ron]` writes the assemblies that
  break kits as a scene (open it in the editor) and its sheet.
- `cargo xtask kit list [--json]` lists the project's kits.
- Replacing a part: change its `prefab.path` to another part of the same kind; its overrides stay.
- Say what an instance is with `kit: Some((kit: "kits/town", part: "footing"))` (scene 18). The
  Kit tab writes it. `scene check` then names each `foundation` part that floats above the ground,
  the ground being the entities tagged `ground` (or on the `ground` physics layer) with a box or
  ramp collider.
- A run: an entity with a `points` prop (`Vec3s`, drawn as a path gizmo) and
  `run: Some((kit: "kits/town", name: "retaining_wall", seed: 3, ground: Slope))` becomes the
  pieces on resolve. `ground` is `None` (follow the path's own heights), `Slope` or `Step`.
  Its boxes are turned about Y, exact for casts and overlaps. The `CharacterController` meets
  their world bounds, so a diagonal segment is cut into short boxes (up to 6 for 3 m at 45
  degrees, 0.25 m of excess); each is a node and a solid, so a run along an axis costs least.
- A run's `ground` takes boxes, ramps and `collider: Mesh` entities (the model needs its
  `collision` key in the manifest), so the ground can be the drawn one.
- A game crate that walks a scene compiles it in: `cargo xtask scene export <scene.ron>
  <crate>/src/x_gen.rs`, with a test that the committed file is the export
  (`examples/old-street/tests/codegen.rs`). A baked scene must be `'static`, so it can't sit in
  an asset group.
- `loosen: Some((seed: 1, turn: 2.0, offset: 0.03, scale: 0.02))` crooks an instance (or a run's
  pieces) without touching its transform: degrees, meters, a fraction. Limits past what the kit
  hides are cut with a warning. In the editor: Arrange > Loosen.

The engine's own kit is `kits/old_town.kit.ron` (old houses and a garden wall run), and
`scenes/old_town_kit.scene.ron` builds a house and two walls from it. Its models are in the
asset group `old_town`: a scene that uses them says `requires: ["boot", "old_town"]`.

Planning a kit (issue #364): pick the footprint from the smallest room the game needs, make
`snap` half of it, and list walls, corners (in and out), openings, a foundation and a roof edge
before any variant. Every variant of a part keeps the borders untouched.

## Per-platform variants (`platforms`)

One scene, three looks — no `cfg` in game code. A platform without a variant draws the
entity as written ("same as PC"). The 3DS field is `n3ds` (RON names can't start with a
digit).

```ron
(
    name: "tree",
    model: Some((path: "models/tree", material: Some("materials/leaf"))),
    platforms: (
        n64: Some((model: Some("models/tree-low"), material: Some("materials/leaf-flat"), scale: Some((0.9, 0.9, 0.9)))),
        n3ds: Some((visible: Some(false))),     // not drawn there (subtree too), still solid
        // pc: Some((disabled: true)),          // not on PC at all: no draw, collider or node
    ),
),
```

- `model` / `material` replace the `model` component's; `scale` replaces the scale of this
  entity's own model (or instanced prefab) — its children keep theirs.
- **`visible: Some(false)` keeps the collision**: a collider, trigger or character stays, as a
  node without a model; cells, portals, props, lights and sounds leave with the look.
  `disabled` removes the entity. The entity's own
  `visible: false` (the hierarchy's eye) leaves it out of every platform. Ask a platform's
  collision with `cargo xtask physics check|query --platform n64`.
- **Variants are a look.** The collider keeps the PC model's bounds and scale (gameplay is
  the same on every target); only `disabled` removes it.
- Who resolves them: the editor's Game view (its N64/3DS/PC profile), Play here,
  `TRINO_SIM=n64 TRINO_SCENE=…` on PC, `cargo xtask scene export --platform n64|3ds`, and
  the `[scenes.*]` bake of each platform (`bake_scene_for`).
- `cargo xtask scene check` resolves every scene for each platform and fails when a
  platform draws a model the manifest doesn't bake for it (`platforms = ["pc"]`): give the
  entity a variant for that console. Only the platforms of `trino.toml [project]
  platforms` are checked (all of them in a folder without a `trino.toml`).
- It also warns when the scene's camera, or a camera entity, is inside a solid collider or
  under a surface it then does not see (a terrain from below). `--json` prints the scenes,
  errors and warnings.
- In the editor: Inspector › **Platforms** (PC / N64 / 3DS columns; "= PC" is "same as
  PC"; the N64 column shows the variant's estimated N64 time per draw).

### Hardware tiers: `n64_expanded`, `n3ds_new` (scene v5, prefab v4, ADR 0020)

The N64 with the Expansion Pak (8 MB) and the New 3DS (2 cores at 804 MHz) have keys of
their own. A tier without a variant takes its console's, which takes the base entity:

```ron
platforms: (
    n64: Some((model: Some("models/crowd-low"))),
    n64_expanded: Some((model: Some("models/crowd-mid"))),   // the Pak's RAM
    n3ds_new: Some((scale: Some((1.0, 1.0, 1.0)))),          // else the 3DS's
),
```

- The same keys go in LOD levels (`platforms: (n64_expanded: Some(At(30.0)))`),
  particle caps (`n3ds_new: Some((max: Some(48)))`) and manifest model `platforms`
  (`["n64_expanded"]`: in the ROM, loaded with the Pak only).
- The console's ROM / app holds both resolutions; the runtime loads its tier's. Content
  without tier variants bakes exactly as before.
- Preview: the Game view's "N64 + Expansion Pak" / "New 3DS", `TRINO_SIM=n64x|3dsnew`,
  `scene export|budget --platform n64_expanded|n3ds_new`. `scene check` resolves the
  tiers too (a tier-only model drawn on the base console fails it).

## Painted masks (`paint`, `auto_masks`; ADR 0128)

Two buildings of one model differ by their masks: four values per vertex of the placed
instance (palette entry, dirt, occlusion, wet). The mesh stays shared.

```ron
(
    name: "house-3",
    model: Some((path: "models/house")),
    // From the surroundings, at the bake, in this order.
    auto_masks: [
        Ground(height: 0.6),                  // dirt rising from the ground under it (see below)
        Occlusion(strength: 0.5, distance: 1.0), // darker against neighbours
        Wet(below: 0.3),                      // below a world height
        Moss(up: 0.7, north: 0.3, strength: 0.6), // faces up and north (-Z)
    ],
    // Hand or agent paint, over them (without `.tpnt`).
    paint: Some("paint/town/house-3"),
)
```

Paint, then look:

```text
cargo xtask paint fill scenes/town.scene.ron house-3 --channel dirt --value 0.8 --where "y < 0.5"
cargo xtask paint info scenes/town.scene.ron --json
cargo xtask scene shot scenes/town.scene.ron --out target/shot.png
cargo xtask scene check            # each console tier's memory with its painted copies
```

- `Ground` measures only from flat, solid items tagged `ground` or named `ground`,
  `ground-*`, `ground_*` (any part of the name path): tag the street's paving, or the mask
  gives nothing and `scene check` says so.
- The automatic `Occlusion` ignores doorways' `stand_in` cards and door leaves.
- One `.tpnt` per instance: a copy of an entity (duplicate, a prefab placed twice) gets its
  own file at the next stroke or `fill`. `paint:` must start with `paint/` or `assets/`.
- `paint` and `auto_masks` go on the entity that draws the model. A group or a prefab
  instance hands neither down (write `auto_masks` in the prefab's parts), and a kit run's
  pieces cannot be painted.
- A surface whose layers are weighed by vertex colors (`vertex_weights`) shows no paint on
  the PC and the Web; `entry` paint changes no color of a model without a palette.
- On a palette model a mask starts from the model's own surfaces: `entry` swaps the surface,
  `dirt` shows the palette's dirt picture, `occlusion` and `wet` darken. A console's painted
  copy takes the entry's mean color and tint group. An entry the palette lacks fails the
  bake.
- `--channel entry|dirt|occlusion|wet`; `--value` 0..1 (`entry`: 0..15); `--where` compares
  a world coordinate (`x`, `y`, `z`) of the vertex; `--cover` below 1 mixes with what is
  under it. `fill` adds the `paint:` line itself (an override on a prefab instance).
- Only vertices take paint: a wall of two triangles cannot have a dirt band. Add loops in
  the model first (`blender-asset`, `arch_tools.loops`/`density`).
- After a model changes: `cargo xtask paint transfer <scene> [entity] --dry-run`, read what
  would be lost, then without `--dry-run`. A PC bake fails on a lossy change until then.
- Consoles draw a recolored copy of the model per distinct mask. `platforms: (n64:
  Some((masks: false)))` leaves that instance unpainted there.
- **Paint or decal (#373)?** Paint for what follows a whole surface and needs no texture:
  grime, damp, which surface entry a patch shows. A decal for a shape with an edge: a
  sign, a crack, a stain, a poster.

## Projected decals (issue #373, ADR 0129)

A leak, a stain, a crack or a poster cut onto whatever static geometry is behind an entity:

```ron
(name: "leak", static: true, transform: (pos: (2.0, 2.1, 0.1), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
 decal: Some((material: "materials/grime", size: (0.6, 1.8, 0.4), angle: 60.0, fade: 0.1,
              order: 0, on: ["brick"], rect: (0.0, 0.0, 1.0, 0.25)))),
```

- It projects along the entity's **local -Z**. With no rotation it looks at a wall that faces
  +Z; `rot: (-90.0, 0.0, 0.0)` looks down at a floor. `size` is the whole box, depth last:
  keep the depth small (0.2–0.4 m), or it also marks what is behind the wall's face.
- The entity has no `model`. The material is an ordinary one; `texture` with alpha, `tint`.
- Receivers are `static: true`, opaque and not water. `on` narrows them by tag or collision
  layer. `angle` leaves out faces turned further away (a sill's side).
- `rect` picks a strip of a sheet. The starter marks (`assets/trims/decals.trim.ron`, group
  `decal_marks`: the scene must `require` it) are `materials/decal-<name>`; give each its
  strip's rect and a box of its shape, or stretched pixels show:
  `leak` `(0, 0, 1, 0.25)` 2 × 1 m, `damp` `(0, 0.25, 1, 0.4375)` 2 × 0.75, `soot`
  `(0, 0.4375, 1, 0.625)` 2 × 0.75, `crack` `(0, 0.625, 1, 0.75)` 2 × 0.5, `moss`
  `(0, 0.75, 1, 0.875)` 2 × 0.5, `wear` `(0, 0.875, 1, 1)` 2 × 0.5. Damp and moss go with
  their bottom edge on the ground. Dropping one in the editor sets both.
- Decals of one material, `order` and cell are one draw.
- On a wall with `parallax` over one height map (PC, Web) the mark follows the stones: keep a
  clear border in its `rect`, since the picture shifts inside the mesh. Over layers, a
  palette or a see-through wall, or with an unlit or layered decal material, it lies flat
  over the relief and `scene check` says so.
- Where water runs, where hands touch, where feet pass: a leak under a sill, damp at the foot
  of a wall, a crack across the seam of two kit pieces, wear on the floor before a door.
- The N64 draws decals on the CPU (64 triangles at most each): leave the small ones out
  (`platforms: (n64: Some((disabled: true)))`) or burn them into the wall's vertex colors
  (`platforms: (n64: Some((decal: Some(Burn))))`, which needs vertices where the mark is).
- `cargo xtask scene check` refuses a decal that touches nothing, lies on nothing static or
  cuts too many triangles; it warns of a receiver with LODs (the decal does not follow
  them), a loose thing it skips and a receiver in another cell.
- The mesh is in its receiver's cell, so the projector may sit anywhere in the tree.
- In the editor, dropping a `decal: true` material on a surface makes the projector and makes
  that surface `static` (one undo step); with Shift the material goes on the model.
- Play here shows decals, plants and painted masks. A project's own game on a scene the manifest does not
  list shows neither (it says so, and `scene check` warns): list the scene under `[scenes]`.

## Gameplay components (all optional)

```ron
(
    name: "crate-a",
    model: Some((
        path: "models/crate",
        // Distance LOD chain: a lighter model (often a fake object), an
        // impostor (2 triangles, `cargo xtask impostor`), then nothing.
        // Each level can start elsewhere per platform, or not be used there.
        lod: [
            (distance: 14.0, path: Some("models/crate-far")),
            (distance: 30.0, impostor: Some("impostors/crate"), platforms: (n64: Some(Never))),
            (distance: 40.0, path: None, platforms: (n64: Some(At(30.0)))),
        ],
    )),
    // Collision for trino_core::physics. `Some(())` = Auto: the model's box.
    // Shapes: Box(size: (x, y, z)) (FULL size), Sphere(radius), Capsule(radius, height),
    // Ramp(size: (x, y, z), dir: PosX|NegX|PosZ|NegZ) (the top rises toward `dir`),
    // Mesh("models/x") (that model's `collision` mesh, ADR 0035). `layer: "pickup"`
    // (written BARE, a name from assets/physics.ron; default layer 0), `one_way: true`
    // (boxes only: jump up through, land on top).
    collider: Some((shape: Box(size: (1.0, 1.0, 1.0)), offset: (0.0, 0.5, 0.0))),
),
// A player's or NPC's body for the engine's CharacterController; origin = feet.
(name: "hero", tags: ["player"],
 character: Some((height: 1.7, radius: 0.3, max_slope_deg: 45.0, step_height: 0.3))),
(name: "coin", collider: Some((shape: Sphere(radius: 0.5), trigger: true)), tags: ["coin"]),
// Shadows (scene v7, prefab v5): cast None|Blob|Mesh|Auto (default Auto: the shape
// where the tier draws shapes, a `radius` m blob on the N64); `receive: true` makes the
// top of the entity's box (collider, else model bounds) a surface shadows land on.
(name: "ground", collider: Some((shape: Box(size: (40.0, 1.0, 40.0)), offset: (0.0, -0.5, 0.0))),
 shadow: Some((cast: None, receive: true))),
(name: "barrel", model: Some((path: "models/barrel")), shadow: Some((cast: Auto, radius: 0.4))),
// Positional looping sound (Ambience plays the nearest sources). On N64 the
// sound needs `loop = true` in the manifest.
(name: "waterfall", sound: Some((path: "sounds/water", radius: 9.0, volume: 0.8))),
// Interior visibility (trino_core::vis): a room is a Cell; everything under
// it belongs to it. A Portal joins two cells by name and should cover the
// doorway opening. Sizes are FULL box sizes around the entity origin.
(name: "kitchen", transform: (pos: (4.0, 2.0, 4.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
 vis: Some(Cell(size: (8.0, 4.0, 8.0))), children: [ /* the room's content */ ]),
(name: "door", transform: (pos: (8.0, 1.5, 4.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
 vis: Some(Portal(size: (0.4, 3.0, 2.0), a: "kitchen", b: "hall"))),
```

Each component ends up in `SceneNode` / `Entity`, and in TSCN and codegen. Keep these
rules in mind:
- **Let the bake make the levels** (ADR 0132): `lods = { levels = 3, error = [0.004, 0.012,
  0.04] }` on the model in the manifest, then `lod: Auto` on the entity instead of a list. Each
  level starts where its error is one pixel for the entity's scale, the camera's angle, the
  picture's lines and the quality preset's `lod_bias`. `Auto(pixels: 2.0)` allows two pixels (half
  the distance), `cull: 300.0` draws nothing past 300 m, `impostor: "impostors/hut"` ends the chain
  in a billboard. `scene check` names the entity whose model has no `lods`. A list written by hand
  keeps its distances.
- A level once drawn stays until the camera is 10 % nearer than its start, and on the PC and the
  Web it comes in over 0.25 s. Code that walks nodes itself keeps a `LodState` per node
  (`draw_nodes_opts` with `NodeOpts::lod`), or one per slot for `EntityStore::draw_in_opts`: one set for
  each view. `EntityStore::draw` and `draw_in` remember nothing and change at once.
- **LOD levels resolve per platform** (`LodDef::distance_on`): `At(d)` moves a level,
  `Never` skips it (the previous level keeps drawing). An impostor level needs the
  impostor baked; otherwise `scene check` warns and that level draws nothing. Games draw a
  chain with `scene::draw_nodes` (or `SceneNode::lod_from(eye).draw(..)`), which handles
  impostor levels. TSCN is v2 since impostor levels (32-byte LOD records): rebake.
- **Blob and planar shadows need a receiver under the caster.** Only the PC map shades
  every surface; on the N64 and the 3DS a caster with no `receive: true` box top below
  its center draws nothing. A big receiver box above the floor (a bridge's collider)
  catches every shadow under it: give such entities a tight collider or no `receive`.
  `cargo xtask scene budget` prints each platform's `shadows:` line (casters, blobs,
  planar, mapped, over budget, receivers; blobs and planar are the ones drawn from the
  scene's camera, the rest are counted as drawing none).
- **Long streets need cascades, not only `distance`** (ADR 0135): one map over 200 m has
  texels tens of centimetres wide and thin beams break. Set `cascades: 0` (or 3) and keep
  `distance` as far as shadows must show; Inspector › Shadows prints the texel size near
  and far, and View › Shadow view › debug paints each cascade. A `BakedScene` carries the
  count (TSCN v28), so a game that loads it gets what the editor shows.
- **Coplanar surfaces z-fight.** Give a mark's material `decal: true` (ADR 0066), or project
  it (`decal:` below, ADR 0129). Water can't
  be a decal: keep it several cm above the ground (the N64's 16-bit z); the showcase pond sits
  at 10 cm.
- **A big mesh around the camera is drawn first and painted over** (a sky dome, a far ring,
  the ground): give its material `order: 1` (-8 to 7, 0 unless set; lower first). The picture
  is the same, and it is shaded only where nothing covers it. Not for an occluder (a house the
  camera stands in): drawn late, what it hides is shaded first. Opaque draws: cost only (but
  for two surfaces at one depth). Translucent ones: it decides who is over whom, before the
  distance. A whole model's (the entity's `material`, ignored in `materials`), ignored on water;
  PC and Web only. A decal's own `order` wins over its material's. View › Overdraw shows it.
- **Portal visibility:** without an exterior cell, a camera outside every cell sees
  everything and nodes outside all cells (`NO_CELL`: walls, sky) always draw. With one, it
  sees what open portals show (below).
- **Up to 64 cells** per scene. A cell's `groups` stream with it (see Asset groups above; up to 64
  distinct groups).

- **A portal's `a` and `b` are looked for from the portal outward:** the cells of its own
  prefab instance first, then those of the instances around it, then the whole scene. So a
  house prefab with `a: "hall"` joins its own hall however often it is placed. A name that
  fits two cells at the same level joins the first one and `scene check` warns, naming both;
  write a longer end of the path (`"east/hall"`).

See `scenes/interior.scene.ron` for a working portal example.

### A house with an interior (scene v18, ADR 0133)

`scenes/door.scene.ron` is the whole recipe. Steps, in order:

1. **The exterior is a cell.** One `vis: Some(Cell(size: (1, 1, 1), exterior: true))` in
   the scene itself (never in a prefab). Every node in no other cell belongs to it, and so
   is drawn from indoors only through an open door or a window.
2. **One cell per house** (`Cell(size: ..)` around the inner faces), the room's content as
   its children. A house turned about Y turns its cell with it; any other tilt is said by
   `scene check`. More than 64 cells in a scene: give a house that is placed often one cell.
3. **Two sides of a wall are two things.** The inner faces are the room's children, the
   outer faces (the shell) are the street's. A house is closed from both sides: the room
   has its own floor, every wall, its ceiling and the door leaf's inner face, or indoors
   with the door shut they are not there. Make the shell at least 10 cm thick and overlap
   it so no light or shadow shows through a crack. The engine moves no leaf: the game
   swings or hides both faces as its `Door` opens. Tag each face `leaf:<the portal's
   name>` (`tags: ["leaf:front-door"]`): the scene player and the editor's preview hide
   them while the door is open, and a game can find them by the tag.
4. **Boxes leave no gap.** Two rooms a doorway joins meet inside the wall between them,
   and a room's box reaches the outer face of its walls to the street: a point in no box is
   the street's, so an eye (an orbit camera) in a gap beside a doorway sees neither room.
   `scene check` refuses rooms that do not meet and a doorway that stops short of a room,
   and warns of a room whose box stops short of the outer face of its doorway to the
   street, of a doorway under 10 cm and of a street model inside a room by more than the
   wall's thickness.
5. **The front door is a portal** that starts shut: `Portal(size: (1.2, 2.2, 0.4),
   a: "inside", b: "street", open: false, preload: 4.0, limit: 2.0, stand_in: true)`.
   `size` spans the whole thickness of the wall (a portal also covers the gap between two
   boxes). `preload` (default 8 m) is how near the eye loads the room behind the shut door,
   `limit` (2 s) how long an opening waits for it, `stand_in: true` with a `model` on the
   entity is the black plane the game draws while the door is `covered`. `draw_nodes` never
   draws it and an `EntityStore` spawns it hidden: set its `visible` to `door.covered()`.
6. **Per-room environment:** `Cell(.., environment: Some((ambient: 0.25,
   ambient_color: (255, 236, 200), exposure: -0.5)))`; what is left out is the
   scene's, but `fog`: a room has the fog it says, or none. The game blends it across an open doorway with
   `vis::blend_env(a, b, t)` from `Cells::crossing(eye, metres)`.
7. **Game code, once a frame:** `door.update(..)` (or `step(..)` when the door is
   simulated), `cells.visible(..)`, `groups.stream_at(..)`, then draw with the mask. A
   simulated door (its collider follows the leaf, or it is in `state_hash`) uses `step`,
   which never reads the asset groups, and `cover` for what to draw; `update` follows
   this machine's loading and is presentation only. A level with an exterior streams with
   `stream_at`, never `stream` (the street would load every room with an open door).
8. **What the engine leaves to the game** (ADR 0133): a `Door` shuts through a body
   standing in it (ask the physics first), sounds ignore cells, a drawn room's lamps
   light through its walls, and `CellWorld` needs `cells_under` of every body, street
   characters too.
9. **The budget** (`cargo xtask assets check`) is the street's groups plus one house's
   at a time; give each house's own assets a group of their own and name it in its
   cells.

### Lights (scene v10, prefab v8; issue #176, ADR 0088)

- `light: Some(())` on an entity is a white point light that reaches 6 m; change `color`,
  `intensity`, `radius`, or `kind: Spot(inner: 20.0, outer: 30.0)` (half-angles, degrees). It shines
  along the entity's +Z: `rot: (90.0, 0.0, 0.0)` points it down. Its reach ignores the entity's scale.
- Put as many as the place needs: a frame gets the best 8 (PC, Web), 4 (3DS) or 2 (N64) from the
  camera. `cargo xtask scene budget <scene> --platform n64` names them and the ones left dark; a lamp
  that must be lit on the N64 wants a short `radius` on its neighbors or a bright bulb material.
- The per-vertex targets light a floor only where it has vertices: cut it in tiles of about the
  lamp's reach / 2, or draw a pool decal (`ground_pool`).
- `shadow: Some(())` casts one, for the two that matter most, on the PC and the Web, only under
  `environment.linear_light`; `scene check` warns without it. What stands in its way needs its own
  `shadow: Some((cast: Mesh))`, as for the sun: a pillar without it casts nothing, and nothing warns.
- A game hands them over itself, each frame: `LightPicker::{pick, apply}` over
  `EntityStore::light_sources(LIGHTS, cells)`. Exported code without that call is dark. The editor, the
  scene player and `scene shot` do it for you.

### Effects and cameras (scene v15, prefab v13; issue #339, ADR 0107)

- `particles: Some((effect: "particles/campfire"))` plays an effect of the manifest at the entity; the
  effect's direction turns with it, its scale changes nothing, a mirror neither (make another effect for a
  bigger fire).
  `playing: false` waits for the game. The caps per platform are the effect file's.
- `camera: Some((fov: 45.0, far: Some(20.0)))` is another view of the scene, along the entity's +Z:
  `rot: (90.0, 0.0, 0.0)` looks down. `far` leaves out models that lie wholly past it; it clips nothing, and
  0 or less is no end.
- See them: `TRINO_SCENE=<scene>` plays the effects and Select goes through the cameras; `cargo xtask scene
  shot <scene> --camera <entity>` draws one's view (more of the path when two end in that name).
- In a game: `EffectPlayer<S, N>` over the exported `EFFECTS` (or `BakedScene::effects()`), the nearest
  offered first: the first `S` that play have the places. And
  `CAMERAS.of(node).map(|c| c.at(&matrix))`. Nothing plays or looks by itself.
- `scenes/camp.scene.ron` has all of it; its fire is a prefab whose parts carry the effects.

### Linear light on the PC and the Web (issue #185, ADR 0067)

- `environment.linear_light: Some(())` lights per pixel in linear light with the scene's own
  `light`; add `sun: 1.6` (bare, may pass 1), `ambient: Trilight(sky: .., equator: ..,
  ground: .., intensity: 1.0)` or `Sh([..9 linear RGB..])`, `falloff: InverseSquare`,
  `shadow_strength`. The consoles ignore the block: tune `light` for them too.
- Turning it on changes the picture even with equal numbers (sums in linear light are
  brighter than sums of encoded colors). A sun past 1 needs `post` with a tonemap, or it
  clips at white; where the browser has no float target (some WebGL2) it clips even with one.
- It is the frame's: don't draw part of it with `set_linear_light` off, those draws lose
  their mapped shadow. A frame holds 320 lighting states (camera, light, lamps, wetness);
  without the block, 29 (past them a draw loses its lamps and gloss, `light_refused`).
- A material's emissive shows through its texture; a mesh without normals takes the
  ambient's average.
- The sun's shadow then takes only the sun's part, and `ShadowsDef::color` is not read. An
  entity's `shadow: Some((cast: None, unshadowed: true))` keeps it out.
- **Translucent draws** mix encoded values even so. `environment.linear_blend: Some((scene:
  true, ui: true, text: true))` (ADR 0068) mixes them in linear light, class by class, with or
  without `linear_light`: a bright layer at a small alpha over a dark one shows much more.
  Retune alphas after turning it on, not before. With `post`, `scene: true` is the cheap
  setting (no copies), it covers 2D drawn before the last 3D **in view**, and edges average
  light. A panel that must not change when a model leaves the view goes after the 3D, or
  under the three together.
- `reflection: 1.0` makes surfaces mirror their surroundings (ADR 0069): metals in their own
  color, the rest at grazing angles, sharper with `gloss`. They mirror the ambient's colors, or
  `surroundings: Gradient(sky: .., horizon: .., ground: .., intensity: 1.0)`. A metal then gives
  its ambient up: a scene of metals under a dark `surroundings` turns dark. Nothing hides the
  sky from a metal indoors: give such scenes darker colors. With it on, set
  `diffuse: 0.96`, or pale surfaces that are no metal give back more light than they get.
- To match a picture made elsewhere (ADR 0083): `grazing: 1.0` (under a `reflection`) strengthens
  the rim of faces seen edge-on, `metal_shine: 1.0` gives metals the glTF model's highlights
  (GGX), at any gloss; both are 0 by default.
- `cone: Smooth` (an S) or `cone: Squared` (the ramp squared) picks how spots fade toward their
  outer angle (ADR 0089); left out, each `falloff` keeps its own. A sky that three colors can't
  hold is a `SkyTable`, baked and pushed by the game's code, not a scene field.
- Codegen writes `LINEAR_LIGHT`; TSCN carries none.

### Post-processing and glow (issue #64, ADR 0033)

- `environment.post: Some((exposure: 1.0, tonemap: AgX, bloom: Some(()), grading:
  Some("luts/dusk"), vignette: 0.2, grain: 0.0))` — every field defaults; `Some(())` is
  the neutral stack. An `Option` field: `Some((...))`, never a bare `(...)` ("Expected
  option" at parse). Codegen writes `POST`; TSCN carries none.
- Two looks mixed (Bongo-Kart #181, PC and Web): `grading_to: Some("luts/night"),
  grading_mix: 0.4` beside `grading` (0 = `grading` alone). A game animates
  `PostSettings::grading_mix` for a time of day; the consoles' bake grades by `grading`.
- The light's `ground_color` and `rim` take every lit draw on the N64 and the 3DS off the
  RSP/PICA200 (CPU T&L), and the rim lights a floor seen at a grazing angle too: in a
  game, set a rimmed light for the characters and the plain one for the level.
- An entity's `glow: Some((radius: 0.5, color: (255, 220, 160, 200)))` draws a halo of
  `sprites/glow` where the target has no bloom (`mode: Always` for every target);
  codegen and TSCN v6 carry it, `draw_nodes` and `EntityStore::draw` draw it.
- For the consoles: `bake_grading = true` on the scene's manifest entry and `grading` on
  its models; `cargo xtask scene export --platform n64 --bake-grading` for code.

### Accessibility in scenes (scene v8, prefab v6, TSCN v8; issue #96)

- A model's color slots: `model: Some((path: "models/player", palette: [(slot: 1, color:
  Semantic("team.home")), (slot: 2, color: Rgb((20, 20, 30)))]))`. `Semantic` names come
  from `assets/palettes.ron` (an unknown one: a warning, the slot stays white); the
  player's color-vision mode picks the alternative at run time. Slots 1..=4, the mesh's
  glTF `_SLOT`s.
- An entity's high-contrast ring: `outline: Some(())` (yellow, 2 px, the model's bounding
  sphere) or `Some((color: (255, 255, 255), pixels: 3.0, radius: 0.8))`. Drawn while the
  player's high contrast is on; one more unlit draw per part (on the N64's RSP).
- Game code draws both with `trino_core::scene::draw_nodes_with(.., &NodeAccess::new(
  data, &settings, Some(&camera)))`; plain `draw_nodes` keeps the base colors.

### Materials per submesh: `materials` (TSCN v12; issue #177, ADR 0059)

A model baked with `submeshes = true` (see `add-asset`) has one range per glTF material. The
entity gives each range a material file, in the order `cargo xtask model inspect` lists them:

```ron
model: Some((path: "models/house", materials: ["materials/wall", "materials/roof"]))
```

- `""` keeps the entity's `material` for that range; the entity's `tint` multiplies each.
  Give **one entry per submesh**: a range with no entry is not drawn (`scene check` warns when the
  count differs from the model's submeshes). At most 8. Works on
  prefab parts and through prefab overrides. An unknown material is a warning; a material's
  `water` is ignored on a range.
- **A material with `maps` or `layers`** (normal, roughness and height maps, blended pictures; ADR 0121,
  `add-asset` › Data maps) draws them on the PC and the Web: each range may have its own. The editor, the
  scene player and `scene shot` show them. A game that draws a baked scene itself calls
  `baked.draw(r, &NodeView { root, time, eye, visible, access })`, an exported one
  `scene::draw_nodes_surfaced(r, nodes, &view, surface_sets())`, and with entities
  `store.spawn_surfaced(r, nodes, sets)`: `draw_nodes` and `spawn_nodes` know no table, draw the textures
  alone and warn once.
- Platform variants swap `model` and `material`, not `materials`: a variant that swaps in a
  model with another range count needs its own entity.
- `scene budget` counts one draw per range (with each range's RSP/GPU plan); `draw_nodes` and
  the editor draw one batch per range, the shadow once.
- **Baked:** a scene with such an entity bakes as TSCN v12 (the others keep their v9 to v11
  bytes); `scene export` writes `surfaces: Some(&node_surfaces(&[..]))` on the node. Read with
  `SceneNode::submesh_surfaces()`; `BakedScene::validate_surfaces()` checks a section.

### Game data: `props` (scene v9, prefab v7, TSCN v11; issue #174, ADR 0053)

An entity (a scene one, or a part of a prefab) can carry typed data a game reads: a `kind`
and fields. A marker with no model and no collider is still a node when it has props.

```ron
props: Some((
    kind: "warp",                                         // names what reads the fields
    fields: [
        (key: "to", value: Entity("gameplay/warp-exit")), // a reference, resolved to a node index
        (key: "lift", value: F32(0.25)),
        (key: "keep_speed", value: Bool(false)),
        (key: "stops", value: Vec3s([(0.0, 0.0, 0.0), (1.0, 0.0, 2.0)])),   // a list: the plural
    ],
)),
```

- **Types:** `I32`, `F32`, `Bool`, `Text`, `Vec2`, `Vec3`, `Color((r, g, b, a))`, `Asset("path")`,
  `Entity("path")`; lists: `I32s`, `F32s`, `Bools`, `Texts`, `Vec2s`, `Vec3s`, `Colors`, `Assets`,
  `Entities`. Keys and kinds up to 255 bytes. Floats finite.
- **Types that need the schema** (scene v14, prefab v12, TSCN v18, ADR 0098): `Enum("walk")`,
  `Enums([..])` and `Flags(["fire", "wind"])` name the field's `options: ["idle", "walk"]`;
  `Struct([(key: "range", value: F32(2.5))])` and `Structs([[..], [..]])` have its `fields: [(key: ..,
  default: ..)]` (four deep at most); `Block((entity: "gate", nth: 1))` and `Blocks([..])` point at the
  second block of the kind `block: "door"` on `gate`. `Curve((post: Loop, keys: [(time: 0.0, value: 1.0),
  (time: 2.0, value: 0.0)]))` is the body of a `.curve.ron`; it and structures need no schema. The game reads
  the option's position (`get_enum`), a bit each (`get_flags`), `get_struct`, `get_list(..).fields(i)`,
  `get_block`, `get_curve`: **never reorder `options`**, add at the end. Messages go to the end of the path:
  `guard: props `stops[1].wait` is bool, but the schema has it as f32`.
- **References** are name paths from the scene root (`gameplay/warp-exit`, as the game's
  `find` sees them). Inside a prefab instance the path goes through the instance and the
  prefab root: `lamp-1/lamp/bulb`. In a prefab, `./post` is the part of the same
  instance, `.` its root. `""` is unset. An unknown name, an ambiguous one, an entity the scene
  does not export (sprite-only, hidden, or left out on a platform) is an error, and reads as
  unset (element by element in a list) wherever a tool shows the scene anyway; `scene check`,
  the bake and `scene export` refuse it. Inside a prefab write `./x`, never a path from the
  scene root (it would point every instance at one entity: an error naming the prefab).
- **`scene check` errors** (each starts with the entity's name): a broken reference, a
  duplicate key, a key whose type differs from the same key of the same kind elsewhere (the
  first entity defines it), a prefab override that changes a field's type or sets a key
  the prefab lacks, no kind, an empty key, a NaN or infinity, an `Asset` the manifest does not
  declare (a prefab path is not an asset), and a kind's key typed differently in another
  scene of the project.
- **Prefab overrides:** `(target: "bulb", props: [(key: "rate", value: F32(9.0))])`: a value of
  an existing key, same type.
- **Several blocks** (scene v13, prefab v11, TSCN v17, ADR 0097): `blocks: [(kind: "mover", fields: [..]),
  (kind: "trigger", enabled: false), (kind: "trigger", fields: [..])]` **instead of** `props`, in the order
  the game reads them. Override of one: `(target: "bell", blocks: [(kind: "trigger", nth: 1, fields:
  [(key: "n", value: I32(3))])])`, `nth` from 0 (`props: [..]` there is whichever block is first: with
  several, name it). Read `baked.blocks(node)`, `block(node, "trigger", 1)`,
  `block.enabled()`. Messages name one as `post [trigger #2]` (the second).
- **Baked:** a scene with props bakes as TSCN v11 (the writer picks the lowest version that holds the
  scene: turned boxes alone are v10, neither is the v9 blob it always was). `scene export` writes `PROPS_BYTES` and `PROPS` (a `PropsSection`) beside `NODES`,
  the same bytes. Read with `BakedScene::props(node)` / `PROPS.props(node)`:
  `get_f32("speed")`, `get_ref("to")`, `get_list("stops")`, strict about the type,
  no allocation. `BakedScene::parse` does not look at the section (a console ROM that never
  reads props links none of its validator): call `scene.validate_props()` in a test or a
  tool for a blob from anywhere else.
- **Schema (`assets/props.schema.ron`, ADR 0092):** `(version: 1, kinds: [(kind: "warp", help: "..",
  fields: [(key: "lift", default: F32(0.25), min: 0.0, max: 4.0, unit: "m", gizmo: Sphere)])])`. The
  default's variant is the type. Gizmos: `Sphere` (`F32`), `Box` and `Point` (`Vec3`), `Path` (`Vec3s`),
  in metres, not scaled by the entity; with options (ADR 0102): `gizmo: Box(offset: "center", scaled:
  true, color: (255, 120, 60), arrow: true, label: "Pushes")`, `offset` being the key of another `Vec3` field of
  the kind (an unknown option or key is an error); a `Path` also takes `closed` and `smooth`, each `true`,
  `false` or the key of a `Bool` field (`gizmo: Path(closed: "loop", smooth: true)`, ADR 0108): the game reads
  its own `Bool` and walks `trino_core::path::Path::new(list, shape, closed)`; a point written twice is a corner
  in a smooth one. In the editor's Scene view the Shape tool (T) moves its points, adds one (Shift + click or drag
  the line) and deletes one (Ctrl + click, or Delete over it). With the file, every kind and key must be in it and every
  number in range (`pad: props `lift` is 9 m, out of the schema's range (0 to 4 m)`); add a new
  kind there first. A key left out is fine and reads as `None`: the default is only what the
  editor writes. Without the file, the first entity of a kind defines the types. A tool of the project may
  write the file (`trino_scene::schema::PropsSchema`, `to_ron`, `problems`; the format is stable).
- **Tags (`assets/tags.ron`, ADR 0104):** `(version: 1, tags: [(name: "player", help: "..")])`. With the
  file, `scene check` refuses a tag that is not in it (and names the closest one); add a new tag
  there first. Without it a tag is any text.

### Collision (issue #66, ADR 0035)

- **The worked example** is `scenes/physics_playground.scene.ron`: a walkable 30° ramp,
  a 50° one that slides, stairs of 0.25 m steps, a one-way platform, a mesh dome and a
  trigger on the `pickup` layer.
- **The prim `ramp`** rises toward +Z, so a `ramp` model wants `Ramp(..., dir: PosZ)`
  with `offset: (0, 0.5, 0)` (its pivot is the bottom).
- **Checking without the editor:**
  - `cargo xtask physics check <scene> [--json]` reports overlapping solids, unnamed
    triggers (`Entity …`), unknown layers, mesh colliders without a baked `collision`,
    ramps steeper than any character, and the collision budget per platform;
  - `cargo xtask physics query <scene> --ray x,y,z dx,dy,dz | --drop x,y,z |
    --overlap c h | --cast sphere:r from to` asks what the engine answers;
  - `--drop` settles a character at those feet.
- **Layers:** `cargo xtask physics layers [add|remove|set a b on|off]` edits
  `assets/physics.ron`, the same file as the editor's Project › Physics page.
- **Turned colliders (issue #181, ADR 0035 §17):** a `Box` under an entity turned about Y
  (`rot: (0, deg, 0)`, any parent scale that keeps it a box) is exact in rays, casts,
  overlaps and triggers; the engine's `CharacterController` still meets its bounding box.
  Pitch or roll (`rot.x`/`rot.z`), a turn under a non-uniform parent scale and a ramp not
  on a quarter turn collide as their bounding box: `physics check` warns and names the fix
  (a `Ramp` on a quarter turn or a `Mesh` collider). `physics query ... --penetration`
  asks how deep a shape sits in what the scene has.
- **Physics per cell (issue #115, ADR 0035 §13):** a collider under a `Cell` entity is in
  that cell's physics; it loads and unloads with the cell. The bake writes every cell's
  solids, triggers and grid into the TSCN (v9's physics section), and v8 blobs still load
  (gathered at load).
  - `physics check` lists each cell's part (`cells`: solids, triggers, meshes, its grid)
    and `section_bytes`;
  - `physics query <scene> --cells 0b011 ...` answers with only those cells loaded (a
    drop over an unloaded floor falls; a trigger there doesn't answer);
  - casts are exact against meshes (`"kind": "mesh"`, `"triangle"`), ramps (their wedge)
    and one-way boxes (from above); `--drop ... --fixed` runs the fixed-point controller
    on the fixed-point meshes;
  - the editor's Play › Physics cells toggles the same mask (`TRINO_EDITOR_PHYSICS_CELLS`),
    and the Scene view grays unloaded cells' colliders.
  - `scenes/interior.scene.ron` is the worked example (rooms B and C stream from
    `selftest_level` / `selftest_level2`, room B has a trigger pad);
    `scenes/physics-venue.scene.ron` (generated by `tools/physics_venue.py`) is the
    200-solid load benchmark.
- **Game code** for a streamed level: `physics::load_scene(&scene.view(), ..)` (or
  `TscnView::parse(group_blob)` for a scene in its own group: `BakedScene` needs
  `'static` bytes), `CellWorld::new(parts, ..)`, then each frame
  `world.set_loaded(groups.ready_cells(platform, cells) | world.cells_under(&body))`,
  `controller.step_in(dt, &world, meshes)` and `tracker.end_frame_held(.., &|t|
  world.trigger_live(t))`.

## Static pieces and proxies (ADR 0134)

```
(name: "house", static: true, proxy: Auto, children: [
    (name: "wall", model: Some((path: "models/wall"))),
    (name: "door", static: false, model: Some((path: "models/door"))),   // it opens
]),
```

- `static` (inherited): nothing moves, hides, animates or looks it up. `scene check` refuses it
  with animation, a character, `props`, a `platforms` `visible` variant, or a prop that refers
  to it. A `disabled` variant is fine: that platform's bake leaves the piece out.
- A static piece with nothing else on it leaves the export: a game that finds it by name needs it
  not `static`, or a tag.
- `merge: Never | Always` overrides the per-platform decision; `merge_kb` under `[products]` in
  `trino.toml` caps a scene's merged meshes and proxies (64 KB N64, 256 with the Expansion Pak, 512
  3DS, 16 MB PC, 4 MB Web).
- On the PC and the Web a merge is taken only where it lowers the scene's calls (a mesh's copies are
  one call wherever they stand, so joining copies usually adds calls), and only for pieces up to 2 m
  (half-diagonal of the box) of meshes with at most eight copies in the scene (ADR 0134). It earns
  with many different small pieces of one material. Use `proxy` for what is big and far.
- On the N64 a piece with an edge past 3 m joins nothing (splitting it would take the whole draw off
  the RSP). On the N64 and the 3DS a scene light keeps apart the pieces it reaches from those it
  does not.
- A proxy holds the static, opaque or glass pieces (glass as an opaque face). What it does not hold
  (`static: false`, water, additive parts, a material's alpha cutout, what a LOD culls by hand)
  stays drawn past `D`; sprites, glows and particles too.
- `proxy: At(d)` never drops what would be seen from `d` to fit a console's vertex limit: the
  building keeps its pieces and the report says so (`Auto` takes over farther instead).
- What does not merge: anything translucent, water, toon, outlines, layers, decals, impostors,
  skeletons, markers other than a kit's `snap.*` sockets, blob casters, and casters on a target with no shadow map (under a proxy a
  one-submesh caster is still moved to the proxy's origin, to leave on its frame).
- No cluster spans two cells. Pieces culled by hand at other distances stay apart. A LOD chain is
  the model's (`model: Some((.., lod: [..]))`): an entity's own `lod:` is ignored without a word.
- `cargo xtask scene budget <scene> --platform n64` prints every decision with its reason;
  `--no-products` gives the numbers before.

## Foliage rules (`assets/foliage/<name>.foliage.ron`, issue #374)

Which plants grow, how many per m² and what they keep off. Validate with
`cargo xtask foliage check [--json]`.

```ron
(
    species: [
        (model: "models/foliage_grass", per_m2: 6.0, scale: (0.7, 1.2), slope: (0.0, 35.0),
            align: 0.3, wind: 1.0, tint: ((255, 255, 255), (225, 240, 180))),
    ],
    keep_off: ["wall", "road", "door"], margin: 0.15, seed: 7,
)
```

- `per_m2` is before the area's density; raising either only adds plants.
- `align`: 0 stands upright, 1 lies on the surface (ivy on a wall: `slope: (0.0, 120.0)`).
- `shadow: true` on a species casts its shape: into the shadow map on the PC and the Web
  (swaying), flat on receivers on the planar tier (one draw a plant: a few bushes, not a
  lawn), nothing on the N64's blob tier or from the consoles' merged patches. Off by default.
  No species of the engine's rule files casts. A casting one is drawn plant by plant into the
  sun map, out of view too, and a swaying one makes the map be drawn again every frame.
- The same rules and seed give the same plants on every host. A painted density map or a
  changed wall moves only what it touches.

An entity scatters them (scene v18; the editor's Inspector › Add component › Foliage):

```ron
(name: "lawn", transform: (pos: (0.0, 0.0, 4.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
    foliage: Some((rules: "foliage/lawn", area: Box((8, 2, 12)))),
    platforms: (n3ds: Some((foliage: Some(0.2))), n64: Some((foliage: Some(0.0))))),
```

- `area`: `Box((x, y, z))` around the entity (the ground is searched inside its height),
  `Mesh("models/x")` (on its surface, but not where another surface is within a metre above
  it: a house's floor over the lawn), `Map(file: "lawn.png", size: (x, z))` (red channel of
  a PNG in `assets/foliage/`, white is full).
- The ground and `keep_off` come from the scene's solid items: tags or collider layers.
- PC and Web draw every plant instanced; consoles draw merged patches and count their
  triangles against `Caps::max_foliage_tris` (0 on the base N64). The engine's plants are
  PC and Web only, so they don't grow on consoles: name models baked for them (the manifest's
  `platforms`) in a console game's rules.
- `cargo xtask scene budget <scene> --platform n64` lists the plants and triangles;
  `scene check` fails past the ceiling.

**Painting by hand** (ADR 0130 §11): a lawn with `paint: Some("paint/<scene>/<entity>")`
reads `<that>.plants.ron` beside the scene: `density` rows (two hex digits a cell, in the
entity's own x and z, `00` bare to `ff` full) and `out` holes (single plants). It survives a
new seed, rule or wall. Don't hand-write the numbers; use the strokes (world x and z, and
`--json`):

```
cargo xtask foliage info <scene> <entity>                            # the lawn and its file
cargo xtask foliage paint <scene> <entity> --at "0,2; 3,2" --radius 1.5 --value 0   # bare a path
cargo xtask foliage paint <scene> <entity> --at "0,2" --tool erase   # or --tool smooth
cargo xtask foliage take <scene> <entity> --at "1.4,2.1"             # the one plant there
```

`paint` writes the file and the scene's `paint:` line (comments kept).

**Wind** (TSCN v29): `environment: (wind: Some((direction: (1, 0), strength: 0.25,
gust: 0.6)))`, strength 0..=4, gust 0..=1. Plants move on the PC and the Web; without it they
stand still. A game on a baked scene:

```rust
// update: the blobs (render has no platform); then each frame in render
r.set_wind(time, scene.wind().as_ref());
let view = trino_core::foliage::FoliageView::new(camera.eye);
scene.draw_plants(r, &view, visible, |id| self.blob(id));   // after draw_nodes
// self.blob: what update copied from platform.group_blob(id) (boot's and a loaded group's;
// platform.blob answers boot's alone, so a grouped scene would show no plant)
```

Exported code names its plants instead (`pub static PLANTS: PlantList`, only for a scene
with plants): `trino_core::foliage::draw_plants(r, &view, &PLANTS, visible, |id| self.blob(id))`.
A lawn painted bare, and a console, leave the list empty, not out.
The scene stays declared in `[scenes.*]` (`blob = false`): its bake writes the plant blobs.
The editor's export has no `PLANTS`; use `cargo xtask scene export`.

## Prefab

```ron
(
    version: 2,
    root: (
        name: "lamp",
        children: [
            (name: "post", model: Some((path: "models/lamp-post", material: Some("materials/metal")))),
            (name: "bulb", transform: (pos: (0.0, 2.5, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
             model: Some((path: "models/lamp-bulb", material: Some("materials/glow")))),
        ],
    ),
)
```

Instances are **linked** (edit the prefab → every instance follows). Overrides address
children by `/`-joined names below the root (`"trunk/leaves"`) and may set `material`,
`tint`, `visible`, `props` (values of keys the prefab part already has, same type), `transform:
(pos: .., rot: .., scale: ..)` (any of the three, bare; the rest follows the prefab), `shadow: Some((..))`
and `collider: Some(Replace((..)))` or `Some(Remove)` (scene v11, prefab v9). `palette_tint: [(tint: "walls",
color: "#d9c27a")]` gives one instance its own colors of a surface palette's tint groups: the whole list in
place of the part's (issue #367). Prefabs may nest; cycles are reported, not followed.

Since scene v16 and prefab v14 (issue #334, ADR 0103) an override also says:

- `model: Some(Replace((path: "models/x")))` or `Some(Remove)`, and `light:` the same way. Whole
  components; `material` and `tint` go over the new model. (Over no model at all they do nothing, and `scene
  check` warns; the scene still bakes.)
- `removed: true`: the part and what is under it are not in this instance.
- `added: [(name: "blade", ..)]`: entities under the part, after its own children. `./x` in their props
  is from the prefab's root. No other override can target one: edit it where it is written. An instance of
  the same prefab can be one of them; in the prefab's own file it is a cycle.

**A variant** is a prefab file with a `base` and no `root`. It follows its base, but where it has its own:

```ron
(version: 14, base: (path: "prefabs/post", overrides: [
    (target: "arm", tint: Some((200, 0, 0, 255))),
]))
```

An instance of it names parts as an instance of the base does (`gate/post/arm`: the root's name is the base's).
The editor opens one like any prefab (Create variant… makes one). `scene check` says what is wrong with one in
its own file, not in the scenes that use it.

## Loop

1. Edit the files.
2. `cargo xtask scene check` (or `scene check scenes/x.scene.ron`) — parses everything,
   resolves prefabs/materials, prints missing references, prefab cycles, stale overrides.
   Exit code ≠ 0 on problems.
3. Price it per console: `cargo xtask scene budget scenes/x.scene.ron [--platform n64]
   [--json]` — draws, triangles, the N64 frame (CPU vs RSP, with every reason a draw
   stays off the RSP) and draws sent but outside the view, from the scene camera, with
   each platform's variants, LOD levels and impostors.
4. Look at it: open the editor (`cargo xtask editor`, `TRINO_EDITOR_SCENE=scenes/x.scene.ron`)
   or play it (`TRINO_SCENE=scenes/x.scene.ron cargo run -p trino-app-pc`). Screenshots for
   agents: the `editor` skill.
5. Console/game code, two ways (both checked to agree byte for byte):
   - **Code**: export the scene, then `include!` the output (see
     `examples/showcase/src/lib.rs`):
     ```
     cargo xtask scene export scenes/x.scene.ron examples/<game>/src/x_gen.rs
     ```
     The output gives you `NODES`, `CAMERA`, `LIGHT` and `CLEAR`. Add a drift test
     like `xtask/tests/scene_codegen.rs` for every exported scene. A scene with
     variants is exported once per console (`--platform n64 …/x_n64_gen.rs`), each
     behind its `cfg` in the game. Game code (UI, a second screen) goes in its own
     modules next to the generated file, never in it: the showcase's 3DS touch panel
     is `examples/showcase/src/panel.rs`, and it switches the exported `LIGHT`'s fog
     or the camera at draw time instead of editing the data.
   - **Data**: declare `[scenes.x] file = "scenes/x.scene.ron"` in the manifest. It
     bakes to a `TSCN` blob, which you load with
     `BakedScene::parse(platform.blob(BlobId::from_path("scenes/x"))?)`. Changing the
     level then needs no rebuild of game code.

   Then, from either source:
   - spawn live entities with `EntityStore::spawn_nodes` / `spawn_iter`;
   - draw with `scene::draw_nodes(r, nodes, &root, t, eye)`, where `eye` drives LOD;
   - cull interiors with `Cells::from_nodes(..)`, `cells.visible(&camera, screen)`
     and `draw_nodes_in` / `EntityStore::draw_in`;
   - query with `scene::find(NODES, "spawn")` and `scene::with_tag(NODES, "coin")`.

## Pitfalls

- A water material (`water:` in the material file, ADR 0015) needs a mesh with UVs and
  its flow in UVs per second. `scene check` reports out-of-range fields. Games call
  `Renderer::set_water(time, ripples)` every frame; a scene played by `apps/pc` or
  the editor gets the clock and the editor's ripples.

- **A portal joins two cells.** Without an exterior cell, what stands in no cell is always drawn,
  so a room with one door needs a second cell outside it (`porch` in
  `prefabs/old-street/house-a.prefab.ron`) and the room's camera still pays for the street: 330
  draw calls there, against 270 in the street view. With `Cell(exterior: true)` the street is a
  cell, seen from indoors only through an open door or a window, and a house turned about Y turns
  its cell ("A house with an interior", above).
- **An instance override has no `materials`**: a prefab placed twice has the same material per submesh.
- `light.ground_color` costs the N64 its RSP path; a scene with `linear_light` doesn't need it.
- The consoles' copy of a place is the same scene: big light models under
  `platforms: (pc: Some((disabled: true)), web: ..)` beside the parts under `n64` and `n3ds`
  (`scenes/old-street.scene.ron`). Textured faces over 3 units deep are split on the N64's CPU
  (`scene budget` says "texture needing splits").

- Logical paths, not file paths: `models/crate`, `materials/wood`, `prefabs/tree`.
- Rotations are degrees in files, radians in `trino_core`.
- `quat: (x, y, z, w)` beside `rot` in a `transform` (scene v12, prefab v10, ADR 0096) **is** the
  rotation. Editing only `rot` in the text turns nothing: change both, or delete `quat`. `scene check`
  warns when they are more than 0.1 degrees apart. In code, `Transform::set_rot` changes both.
- A tool that reads a scene as written (hidden entities, exact places) uses `trino_scene::authored`,
  not `resolve`.
- Removing/renaming a field is a format change: bump the version and add a migration
  (`Scene::from_ron`). Adding an optional defaulted field is not.
- The editor guards unsaved work: if you edit a scene the editor has dirty, it warns
  instead of reloading. Save in the editor first (or edit while it's clean).
