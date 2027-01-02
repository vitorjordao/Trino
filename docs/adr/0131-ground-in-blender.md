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
| `conform` under a house, on the exported ground (3,956 vertices, 6,832 triangles) | 0.25 and 0.25 s |
| `road` over the 57 m of the street (a ribbon of 1,596 triangles), with that conform done | 0.46 and 0.45 s |
| `cargo xtask scene path`, cargo's own start included | 1.1 and 1.7 s |

### A moved house, all the way to the picture

Timed alone on the machine, twice (January 2027): a copy of the project, the editor open on the street
in a compositor with no screen, a virtual pointer moving over its window as a person's hand would.
`house-c` moves 1.5 m in the scene file; headless Blender starts, imports the ground's `.glb`, builds the
house from its parts, runs `conform` and writes the `.glb`; the editor's watcher rebakes and reloads it.
Seconds from the scene's save:

| | First | Second |
|---|---|---|
| The editor shows the house at its new place | 0.37 | 0.24 |
| Blender is done (its start 0.7 s, `conform` 0.28 s) | 1.86 | 1.80 |
| The watcher has rebaked | 2.24 | 2.13 |
| The editor has loaded the new ground | 2.89 | 3.67 |
| The new ground is on screen | 3.87 | 4.64 |

The person's own time (moving the house, going to Blender) is not in it. The GPU's clock was not pinned.
The pointer moved during both runs. Left alone, the editor of that time showed nothing new 10 s after
the export, and did as soon as the pointer moved; that defect is fixed since (a file changed on disk
wakes an idle window).

### Walking on it

#375 asks that a character walk within 2 cm of the drawn ground. Along three lanes of the street the
feet stay within that of the drawn cobbles and ground
(`examples/old-street/tests/surface.rs`, over the walk's collision mesh, which is cut from what is
drawn).

### The helpers alone

What the two helpers did there (`tools/blender/old_street_ground_trial.py`, on the exported
`street_ground` and `house-c`, turned 30 degrees, built from the kit's own parts):

- **Under the house:** asked for the floor's height less 5 cm (`offset=-0.05`), the ground is 0.0 m off
  that height at 3,728 places (Blender's ray casts), up to 1.10 m of fill and 0.73 m of cut, the steepest slope 46.7 degrees before and 47.1 after.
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
  Blender again. After a move, the same `conform` call levels the new place and gives the old one back
  (the mesh keeps the calls); it is still not in the editor.
- **Two grounds.** The consoles draw coarse copies built from the same functions (`street_low_*`), by
  decision: the fine mesh is past their budgets (ADR 0118). So a change has to reach both, and a helper
  run on one mesh is not run on the other.
- **A seam.** The near ground and the hills around are two meshes, and the join still shows a little from
  high up (`birdseye`). Nothing checks that two ground meshes meet.
- **The 3.5 s above ends in a new run of the harness.** The scene player of that time did not load the
  asset groups a scene requires; it does now. The editor shows the street and reloads it live (the trip
  above).
- **Speed on a big ground.** The helpers are Python over every face they reach: see "Big grounds".
- **Layers are not drawn.** The weights are in the mesh and in the helpers' reports. A material file
  can name surface layers now (#188), but the street's ground has no such material, so what is seen is
  the vertex color.
- **The level part is as coarse as the mesh.** Conform levels whole faces, so under a house the ground is
  flat as far out as its edges are long (`flat_past_margin`, 2.02 m on the street).
- **Walls in the ground mesh.** The retaining wall's terrace is part of the ground, so a road beside it
  reaches it. The report counts the wall faces it changes; the person narrows the margin and falloff.

## Big grounds

A 200 x 200 m ground at 0.5 m (320,000 triangles, made for the test), timed alone: `conform` under 6 x 4 m
1.2 s; `road` over 210 m 6.4 s (22 s before the overhang check stopped asking for the whole road at every
far face); a `conform` with that road already on it 7.2 s; `restore` 2.9 s. The mesh keeps 764 bytes of
calls. It is Python over faces and every call does every earlier one again, so time grows with the number
of houses and roads on one ground; that growth was not measured. A face over more than 256 grid cells is
looked at everywhere instead of filling them.

## Decision proposed

Keep the ground a mesh and keep "Terrain: not planned". This is a proposal: the decision is the owner's.
The reasons, in the order they weigh:

1. The round trip is seconds, which is the issue's own test: a moved house was on screen in 3.9 and 4.6 s
   with the editor open.
2. Everything else already works on a ground that is an ordinary model: collision (`TCOL`), shadows, the
   budget view, the consoles' paths. A height field would produce ordinary models too, but its data, bake
   and brushes come first (below).
3. The two operations #375 names that the Blender route did not have, a level place under a building and a
   road that sits on the ground, are mesh operations, and are written here. The street itself needed
   neither: its ground is sunk under each house and its cobbles are a mesh of their own.

What would change this: a game whose ground is shaped by someone who does not use Blender, or a ground
larger than a village, which needs tiles and levels of detail.

## The two alternatives on the same terms

By #375's own list of parts, in the sizes of `docs/BACKLOG.md` (S up to a day, M up to a week, L more).
These are estimates, not measurements.

| Part of #375 | Height field (to build) | Blender route (what is left) |
|---|---|---|
| 1. Data: `.ground.ron`, 16-bit height PNG, control texture, hole mask | M | nothing: the `.blend` and its `.glb` |
| 2. Bake: tiles, levels of detail whose borders match, normals, `TCOL` | M | M: normals, `TCOL` and LOD chains are the model bake's; tiles that meet across levels are by hand |
| 3. Editor brushes (raise, lower, smooth, flatten, slope, paint, holes), picking, undo | L | nothing in Blender; not in the editor |
| 4. Conform | S (the rules are written and gated here, in Python) | done; an editor button S |
| 5. Roads | M | done; crossings M, an editor button S |
| 6. Cliffs: triplanar above a slope (#188 item 2) | M | M, the same renderer work |
| Consoles: coarser grid per platform, layer colors, tiles around the camera | M | M: the street's `street_low_*` meshes are made by its script, and the helpers are not run on them |
| A golden per target, walk within 2 cm, 60 fps painting, docs | M | S: collision "visual" is the drawn triangles; Blender's painting is not the editor's |
| Together | one S, six M and one L: about two months | three S and four M: up to a month, and no editor brushes |

Cliffs and the consoles' ground cost the same either way. The difference is the data, its tiles and the
brushes that paint it: what the height field buys is shaping the ground without Blender.

## The two helpers (`tools/blender/ground_tools.py`)

- **In Blender, on the mesh's own source.** Not a bake stage: what the helpers write is what an artist
  opens and keeps editing, and no manifest key or baked byte changes for a project that does not use them.
- **The calls are kept on the mesh and replayed.** Each call has a name (the building, the road) and its
  arguments; every call does them all again from the untouched ground. So a moved house, a lower height
  or a smaller margin gives what a first run with those arguments gives (gated vertex by vertex). This
  lives in the `.blend`: a `.glb` does not carry it.
- **Only heights change**, in world space, with the same shift in every shape key. UVs, color attributes,
  vertex groups and topology are not touched. Vertices at one place (a split seam of an imported file)
  move together.
- **Nothing is lost.** What each vertex was moved by is kept on the mesh, so `restore` takes the helpers
  (or one name) back and keeps hand edits made since, outside what is levelled.
- **Pads.** A conform's level ground is never moved by a road, so a house and the road beside it go in
  either order.
- **A ground in several objects** is passed as a list and gets one level region. Faces over other ground
  (a deck, a ledge) are left and counted.
- **The road's path is the engine's.** `cargo xtask scene path` places an entity's points as the editor
  does and samples them with `trino_core::path` (ADR 0108), so the spline is not written a second time.
- **No randomness**, so no seed. Geometry uses `+ - * /` and `sqrt` only.

## Not built

The height field, its brushes, tiles and levels of detail; holes; triplanar cliffs (#188); an editor
button for either helper; crossings and junctions of roads (they are said, not solved); an undo step of
the helpers' own (`restore` is the way back).
