# ADR 0131: the ground stays a mesh made in Blender, with two helpers

Status: proposed (January 2027). Issue #375, part of #381. Whether Trino gets a terrain of its own
is the owner's decision; "Terrain: not planned" (`docs/unity/MIGRATING.md`) stays as it is until then.
No scene, prefab or baked format changes.

## Context

#375 asks for a height field sculpted and painted in the editor. Its own first question is whether one
is needed: build the ground of the reference street (#361, ADR 0118) the Blender way, time the round
trip, and if it takes seconds, build only "conform" and "road".

## What the Blender route costs on the street

The street's ground is `street_ground`: a mesh from a script, its height and color functions of the
distance along the street.

One change of height until a picture shows it, measured when the street was built (`docs/OLD_STREET.md`):

| Step | On a quiet machine |
|---|---|
| Blender, headless, the ground alone | 1.7 and 2.2 s |
| Bake, what changed | 0.4 s |
| Load the street's assets again | 0.9 s |
| From the saved script to the picture | about 3.5 s |

Measured again for this ADR, alone on the machine (Blender 5.2.3, two runs each):

| Step | Time |
|---|---|
| `cargo xtask blender old-street --only street_ground` | 3.0 and 1.8 s, the committed bytes both times |
| `conform` under a house, on the exported ground (3,956 vertices, 6,832 triangles) | 0.30 and 0.27 s |
| `road` over the 57 m of the street (a ribbon of 1,596 triangles) | 0.37 and 0.35 s |
| `cargo xtask scene path`, cargo's own start included | 0.94 to 0.95 s |

What the two helpers did there (`tools/blender/old_street_ground_trial.py`, on the exported
`street_ground` and `house-c`, turned 30 degrees, built from the kit's own parts):

- **Under the house:** 0.0 m between the ground and the floor's height at 3,728 places (Blender's ray
  casts), up to 1.10 m of fill and 0.73 m of cut, the steepest slope 46.7 degrees before and 47.1 after.
  The level part reaches 2.02 m past its 0.5 m margin, because the faces there are long.
- **The road:** a grade of 15.3 degrees, level across, the ground at least 1 cm under the ribbon and at
  most 12 cm. With its defaults it would have cut 2.57 m into the terrace behind the retaining wall (115
  faces of the wall changed, and the report said so); level to the cobbles' edge and eased over 0.5 m
  it cut 0.59 m and changed 10.
- **Kept:** UVs, colors, positions in plan and faces as before; the painted weights never lowered.

The street itself is not changed: its ground is sunk 45 cm under each house and the foundations go 4 m
down, so nothing in its pictures asks for it.

## What hurt

- **The ground is a script, not a thing to push.** There is no place to click: a bump is a number in a
  function. A person who models can sculpt it in Blender instead, and then moving a house means opening
  Blender again. `conform` takes that step to one call; it is still not in the editor.
- **Two grounds.** The consoles draw coarse copies built from the same functions (`street_low_*`), so a
  change has to reach both, and a helper run on one mesh is not run on the other.
- **A seam.** The near ground and the hills around are two meshes, and the join still shows a little from
  high up (`birdseye`). Nothing checks that two ground meshes meet.
- **No live reload for this scene.** The scene player does not load the asset groups a scene requires, so
  the 3.5 s ends in a new run of the harness, not in a running window.
- **Layers are not drawn.** The weights are in the mesh and in the helpers' reports, and a scene or a
  material file cannot name surface layers (#188), so what is seen is the vertex color.
- **The level part is as coarse as the mesh.** Conform levels whole faces, so under a house the ground is
  flat as far out as its edges are long (`flat_past_margin`, 2.02 m on the street).
- **Walls in the ground mesh.** The retaining wall's terrace is part of the ground, so a road beside it
  reaches it. The report counts the wall faces it changes; the person narrows the margin and falloff.

## Decision proposed

Keep the ground a mesh and keep "Terrain: not planned". The reasons, in the order they weigh:

1. The round trip is seconds, which is the issue's own test.
2. Everything else already works on a ground that is an ordinary model: collision (`TCOL`), shadows,
   the budget view, the consoles' paths. A height field format would need each of those again, plus
   tiles, levels of detail that meet, brushes and an editor mode (the issue's size is XL).
3. The two things the street actually needed from a terrain, a level place under a house and a road
   that sits on the ground, are mesh operations.

What would change this: a game whose ground is shaped by someone who does not use Blender, or a ground
larger than a village, which needs tiles and levels of detail.

## The two helpers (`tools/blender/ground_tools.py`)

- **In Blender, on the mesh's own source.** Not a bake stage: what the helpers write is what an artist
  opens and keeps editing, and no manifest key or baked byte changes for a project that does not use them.
- **Only heights change**, in world space, with the same shift in every shape key. UVs, color attributes,
  vertex groups and topology are not touched. Vertices at one place (a split seam of an imported file)
  move together.
- **Nothing is lost.** What each vertex was moved by is kept on the mesh, so `restore` takes the helpers
  back and keeps hand edits made since. A second run moves nothing.
- **Pads.** A conform marks its level ground; a road never moves it. So a house and the road beside it go
  in either order (after a conform, the road runs again for its ribbon to ride over the pad).
- **The road's path is the engine's.** `cargo xtask scene path` places an entity's points as the editor
  does and samples them with `trino_core::path` (ADR 0108), so the spline is not written a second time.
- **No randomness**, so no seed. Geometry uses `+ - * /` and `sqrt` only.

## Not built

The height field, its brushes, tiles and levels of detail; holes; triplanar cliffs (#188); an editor
button for either helper.
