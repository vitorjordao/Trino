# Decision tables

What to choose, why, and what each choice becomes on each target **today**. An issue number is
where the choice was asked for, or, where the row says there is none, where the gap will be
closed.

## 1. How to make a detail

Ask the two questions in order: does it change the outline, and how many pixels is it
(`SKILL.md`, "Far, edge, near")?

| The detail | Make it | Why | In Trino today |
|---|---|---|---|
| Changes the outline against the sky (eaves, ridge, corner stones, broken wall) | Geometry | The eye reads the edge before the surface; no texture changes an edge | Every target. Model the edge only; the middle stays flat |
| Sticks out 5 cm or more, near | Geometry | Its shadow moves with the sun | Every target |
| Joints of 1 to 5 cm, near (stones, bricks) | A texture with the shade painted in; model the few stones at the corner or the door | At 1 m a 2 cm joint is 23 pixels: it will look flat from the side, so break the edges | A normal map and `parallax` in the material on the PC and the Web (`maps:`); `relief_edges` on the model for the few edges read, with or without the `parallax`: the strip takes the march's place near the edges (ADR 0124 §6; not on a skinned model) |
| Same, over 10 m away | A texture that repeats | Under 3 pixels | `mipmaps = true` on the PC and the Web |
| Grain under 1 cm | Texture, or a detail layer (`detail` in a material) | No outline, no shadow | Every target; on the N64 the base can't be `CI4`/`CI8` with a detail |
| A gradient: damp foot, soot, shade under eaves | Vertex color | Free, and it hides the repeat | Every target; needs vertices where the color changes |
| A stain with a shape | Another texture on those faces, or a decal | A shape needs texture pixels | `decal: true` on faces that lie in the surface; not projected (#373) |
| Plaster that fell off and shows brick | Cut the faces and give them the other material, with a modeled lip when near | The border is an outline | `layers:` in a material, by mask or vertex weight, PC and Web; the consoles draw the base |
| Leaves, ivy, grates, nets | Cards with holes in the texture | The outline is in the alpha | `alpha_cutoff: 0.5, double_sided: true` in the material. The consoles ignore the cutoff: look at it there, or leave the card out. A foliage rules file scatters models of them and the wind moves them (ADR 0130) |

## 2. One long model, or a segment

| Thing | Make | Why |
|---|---|---|
| Wall, kerb, fence, retaining wall, ridge tiles | A segment of 2 to 4 m, an end and a corner | One mesh drawn many times shares a call on the PC and the Web; what is out of view is dropped whole; the curve is free |
| A wall with one special place (a gate, a breach) | The same segments and **one** special part | The special part is what people remember |
| Ground, river | Tiles: 8 m far off, down to 2 m where the camera goes (the showcase's river) | A mesh is culled by its whole sphere, and on the N64 a mesh that crosses the camera leaves the fast path whole |
| A house | Shell, room, and the few things that move | The room has its own cell and light |
| A tower seen from everywhere | One model, its own light version | It is the landmark: spend here |

Repeat with the editor's Arrange › Array, one prefab instance per segment, or a kit's run,
which lays segments along a path (`run:` on an entity, ADR 0126).

## 3. Where the texture comes from

| Use | For | Cost | In Trino today |
|---|---|---|---|
| A texture that repeats | Walls, roofs, ground | One texture for the whole place | Yes; the repeat shows at a distance: break it with tint, vertex color and things in front |
| A trim: one texture of horizontal strips, geometry laid on a strip | Beams, cornices, skirting, plank edges | One texture for every border; one draw with its neighbours | A trim layout (`assets/trims/`), `trim_tools.py` for the UVs, `cargo xtask trim check` (ADR 0125) |
| Vertex color or a tint alone | Far houses, all of the N64's distance, painted wood | No texture memory | Yes, every target |
| A palette entry (many materials in one draw) | Ten materials in one house | One draw | No (#367). Today each material is a draw |
| A unique texture | A sign, a door with a story, one landmark | A whole texture for one thing | Yes; spend it where the player stops |

## 4. Dirt and wear

| Use | When | Cost |
|---|---|---|
| Vertex color | The change is soft and wider than your vertices are apart | None |
| Another tint (a material with the same texture) | Two houses must not be twins | None: two cottages are 15 draws in 8 calls on the Web, the same with another roof color |
| Another material on some faces | The edge is hard and large | A draw per house |
| A decal | It has a shape, and the wall is used elsewhere clean | A draw each; 0.47 ms on the N64 |
| Paint it in the texture | Only when it may repeat with the texture | None, and everyone sees the repeat |

## 5. Repeat, merge, proxy, impostor, hide

| Situation | Do | In Trino today |
|---|---|---|
| The same mesh many times | Nothing: draw it many times | PC and Web share the call when mesh, texture and light agree; on the consoles each copy is a draw |
| Twenty small things that never move, near each other | One model made in Blender | By hand; the engine merges nothing (#378) |
| A house past 40 m | A light version in `lod`: outline and door, no window, faces under 3 m for the N64 | You make it (`shell(lite=True)` in `cottage.py`), or `lods = { .. }` on the model and `lod: Auto` (ADR 0132). The PC and the Web fade between levels; the consoles switch, so put it where the change is under a few pixels |
| A group of houses on the far hill | One model of the whole group, vertex color only | By hand (#378) |
| A tree or a house past 100 m | An impostor | `cargo xtask impostor new <name> --model models/x`: bakes vertex colors and the model's own textures; `--material` for the material's; on the N64 a billboard is two textured triangles on the CPU: measure it, it can cost more than the mesh |
| What is behind a wall | Cells and portals | Inside a cell, only what the portals show. With an exterior cell the street is one too, and a shut portal hides its room (ADR 0133); without it, from outside every cell is drawn |
| Past the fog | `(distance: 160.0, path: None)` | Every target |

## 6. Where the hours go

In this order: the grey street (proportion, outline, light), the modeled edges, the joins and
what covers them, then the two or three textures, then the small things. Two rules behind it:

- **Value before color.** Look at the texture in grey: if the stones don't read, color won't
  help. With a normal map (PC and Web) or a relief, make the height first for the same reason.
- **Borders before middles.** Nobody looks at the middle of a wall.

## 7. What each choice becomes on the consoles

| On the PC and the Web | 3DS | N64 |
|---|---|---|
| Up to 8 parts, a texture each | The same, a draw each; **textured meshes are transformed by the CPU** | The same; a textured draw whose edges must be split leaves the RSP |
| `mipmaps` | None: smaller texture, or none far away | None |
| Surface layers | The base texture alone: make a variant with the blend painted in | The same |
| `alpha_cutoff`, `Blend::Multiply` | The cutoff is ignored; multiply draws as plain alpha | The same |
| Sun shadow map | Planar, on surfaces that receive | Blobs; two planar casters a frame |
| Screen ambient occlusion | `ao = { .. }` on the model bakes it into the vertex colors | The same |
| Per-pixel lamps | 4 per vertex | 2 per vertex |
| A decal | Yes | Yes, 0.47 ms each |
| `lod` distances | Their own: `platforms: (n3ds: Some(At(25.0)))` in the level | Their own; the light model from the start is usual |
