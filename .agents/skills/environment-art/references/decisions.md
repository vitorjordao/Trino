# Decision tables

What to choose, why, what it costs and what each choice becomes on each target. The numbers
are the ones the ADR of each feature measured (`docs/adr/`), on a laptop's integrated GPU for
the PC and in ares or Azahar for the consoles. Yours will differ: measure (stage 10).

## 1. How to make a detail

Ask the two questions in order: does it change the outline, and how many pixels is it
(`SKILL.md`, "Far, edge, near")?

| The detail | Make it | Why | With Trino |
|---|---|---|---|
| Changes the outline against the sky (eaves, ridge, corner stones, broken wall) | Geometry | The eye reads the edge before the surface; no texture changes an edge | Every target. Model the edge only; the middle stays flat |
| Sticks out 5 cm or more, near | Geometry | Its shadow moves with the sun | Every target |
| Joints of 1 to 5 cm, near (stones, bricks) | A texture; model the few stones at the corner or the door | At 1 m a 2 cm joint is 23 pixels: flat from the side, so break the edges | PC and Web: a normal map (`maps:`), then `parallax`. `relief_edges` only where a hero edge is read |
| Same, over 10 m away | A texture that repeats | Under 3 pixels | `mipmaps = true` on the PC and the Web |
| Grain under 1 cm | Texture, or a detail layer (`detail` in a material) | No outline, no shadow | Every target; on the N64 the base can't be `CI4`/`CI8` with a detail |
| A gradient: damp foot, soot, shade under eaves | Vertex color | Free, and it hides the repeat | Every target; needs vertices where the color changes |
| A stain with a shape (leak, crack, soot, moss, a poster) | A projected decal | It needs no vertices and no new material on the wall | `decal: Some((material:, size:))` on an entity, every target (ADR 0129) |
| Plaster that fell off and shows brick | Near: cut the faces and model a lip. Else `layers:` or a palette entry | The border is an outline | `layers:` by mask or vertex weight, PC and Web; a palette entry per vertex (ADR 0123). The consoles draw the base, or the entry's mean color |
| Leaves, ivy, grates, nets | Cards with holes in the texture; many of them, a foliage rules file | The outline is in the alpha | `alpha_cutoff: 0.5, double_sided: true`. The consoles ignore the cutoff: look at it there, or leave the card out |

## 2. What the PC and Web features cost

| Feature | Measured | Where it is worth it |
|---|---|---|
| Normal map, with or without ORM | A wall filling 1080p, 4x MSAA: +0.15 ms, +0.43 ms with linear light | Every near surface |
| Parallax | A surface over 57 % of a 1080p frame: High +1.2 to 1.5 ms, Medium +0.2 to 0.5, Ultra +1.6 to 1.9 | A near wall seen at a slant. The old street dropped it on the cobbles: 0.55 ms and nothing to see |
| `relief_edges` | A 1.4 m box: 7,728 triangles at `divisions = 4`, 14,208 at 6. The old street's corner stone goes from 440 to 88,348 at 3; house A's front corners use 1 (about 11,000). Over 200,000 the bake fails (a whole small house does) | A few hero pieces seen from about 2 m. Never a kit's every wall. At 20 m it is a pixel or two |
| Palette | One texture 3.29 ms for a wall filling the frame; a palette 4.02 with one surface on it, 4.73 with three | It saves draws: ten houses with ten tints are one draw, not ten |
| Cascades | Three maps over one: about the same work walking, 1.5 to 2 times with big movers, and +1.4 to 2.2 ms in the scene pass; up to 4 times the memory | A street or larger, where one map leaks light under the eaves |
| Foliage | A 60 x 60 m lawn at 1080p: about 1.6 ms with 11,205 plants drawn (ADR 0130 §13). Twice the plants and 4x MSAA: 5.7 to 7 ms, over the 3 ms asked | Plant the edges and the corners, not the whole ground |
| `order: 1` in a material | Nothing to pay. In a trial on the old street's `threshold` camera, 18.5 to 14.2 ms | What surrounds the camera and is mostly hidden (sky, far ring, ground), PC and Web. Not a house the camera stands in |
| Levels of detail | The old street's camera: 424,332 triangles to 281,394, and more draws (each part takes its own level) | Dense models seen from far too |

Relief edges also have no strip on a console, and the parallax gives way to the strip near the
edges (ADR 0124). A shader shell would cost fewer triangles and is not built.

## 3. One long model, or a segment

| Thing | Make | Why |
|---|---|---|
| Wall, kerb, fence, retaining wall, ridge tiles | A segment of 2 to 4 m, an end and a corner | One mesh drawn many times shares a call on the PC and the Web; what is out of view is dropped whole; the curve is free |
| A wall with one special place (a gate, a breach) | The same segments and **one** special part | The special part is what people remember |
| Ground, river | Tiles: 8 m far off, down to 2 m where the camera goes (the showcase's river) | A mesh is culled by its whole sphere, and on the N64 a mesh that crosses the camera leaves the fast path whole |
| A house | Shell, room, and the few things that move | The room has its own cell and light |
| A tower seen from everywhere | One model, its own light version | It is the landmark: spend here |

Repeat with the editor's Arrange › Array, one prefab instance per segment, or a kit's run,
which lays segments along a path (`run:` on an entity, ADR 0126).

## 4. Where the texture comes from

| Use | For | Cost |
|---|---|---|
| A texture that repeats | Walls, roofs, ground | One texture for the whole place. The repeat shows at a distance: break it with tint, vertex color and things in front |
| A trim: one texture of horizontal strips, geometry laid on a strip | Beams, cornices, skirting, plank edges | One texture for every border; one draw with its neighbours (`assets/trims/`, `trim_tools.py`, `trim check`, ADR 0125) |
| Vertex color or a tint alone | Far houses, all of the N64's distance, painted wood | No texture memory |
| A palette entry (ADR 0123) | Many surfaces in one draw and ten tints without ten materials, on the PC and the Web; the consoles draw each surface's mean color | One draw (table 2), with its own shader: 1100 to 1500 instructions and 2 to 3 waves, and with `parallax` about 3000 and 2 waves (2.7 times), so march a palette only where the depth is seen. The plain mapped surface's shader is unchanged (1330 instructions, 4 waves). Needs `_ENTRY` per vertex (`arch_tools.masks`) |
| A unique texture | A sign, a door with a story, one landmark | A whole texture for one thing; spend it where the player stops |

## 5. Dirt and wear

| Use | When | Cost |
|---|---|---|
| Vertex color | The change is soft and wider than your vertices are apart | None |
| Another tint (a material with the same texture) | Two houses must not be twins | None: two cottages are 15 draws in 8 calls on the Web, the same with another roof color |
| `auto_masks` and `paint` on the placed instance (ADR 0128) | Damp, moss or grime that differs between copies of one model | PC and Web: each painted instance is a draw of its own, lit on the CPU. Consoles: a copy of the model per distinct mask |
| A projected decal (ADR 0129) | It has a shape, and the wall is used elsewhere clean | One draw per material, order and cell: 100 marks on the old street were one more draw. N64: one mark took a small scene from 2.60 to 4.65 ms |
| `decal: Some(Burn)` on the N64 | The mark is soft and the wall has vertices there | No draw |
| Paint it in the texture | Only when it may repeat with the texture | None, and everyone sees the repeat |

## 6. Repeat, merge, proxy, impostor, hide

| Situation | Do | Note |
|---|---|---|
| The same mesh many times | Nothing: draw it many times | PC and Web share the call when mesh, texture and light agree; on the consoles each copy is a draw |
| Many small **different** pieces of one material that never move | `static: true` on their parent (ADR 0134) | 60 crates and stones: PC 60 to 16 draws, N64 with the Pak 16.8 to 10.3 ms a frame |
| A street of big parts that repeat | Nothing to merge | The old street, all houses `static`, before its last dressing: PC calls 194 before and after; 3DS 45 to 33 draws; N64 no change |
| A one-off house in a town with a kit | Model it, with the town's materials | A kit pays from the third house |
| A house past 40 m | A light version: outline and door, no window, faces under 3 m for the N64 | You make it (`shell(lite=True)` in `cottage.py`), or `lods = { .. }` on the model and `lod: Auto` (ADR 0132). PC and Web fade between levels; the consoles switch, so put it where the change is under a few pixels |
| A group of houses on the far hill | `proxy: Auto` on the parent of the `static` houses | One mesh past the distance the budget picks (ADR 0134). The old street has none: its houses have levels, and equal parts share their calls |
| A tree or a house past 100 m | An impostor | `cargo xtask impostor new <name> --model models/x`: bakes vertex colors and the model's textures; `--material` for the material's. On the N64 it is two textured triangles on the CPU: measure, it can cost more than the mesh |
| What is behind a wall | Cells and portals | With an exterior cell the street is one too, and a shut portal hides its room (ADR 0133); without it, from outside every cell is drawn |
| Past the fog | `(distance: 160.0, path: None)` in `lod` | Every target |

## 7. Where the hours go

In this order: the grey street (proportion, outline, light), the modeled edges, the joins and
what covers them, then the two or three textures, then the small things. Two rules behind it:

- **Value before color.** Look at the texture in grey: if the stones don't read, color won't
  help. With a normal map or relief, make the height first for the same reason.
- **Borders before middles.** Nobody looks at the middle of a wall.

## 8. What each choice becomes on the consoles

| On the PC and the Web | 3DS | N64 |
|---|---|---|
| Up to 8 parts, a texture each | The same, a draw each; **textured meshes are transformed by the CPU** | The same; a textured draw whose edges must be split leaves the RSP |
| `mipmaps` | None: smaller texture, or none far away | None |
| A palette | Each vertex takes its entry's mean color, with dirt and occlusion; no maps, no blend | The same |
| Normal and ORM maps | The color texture alone; `bake_light` on it paints the shade in | The same |
| Parallax | Flat | Flat |
| `relief_edges` | No strip, unless `divisions` names `3ds` | No strip, unless `divisions` names `n64` |
| Surface layers | The base texture alone: make a variant with the blend painted in | The same |
| `alpha_cutoff`, `Blend::Multiply` | The cutoff is ignored; multiply draws as plain alpha | The same |
| Sun shadow map, cascades | Planar, on surfaces that receive; no cascades | Blobs; two planar casters a frame |
| Screen ambient occlusion | `ao = { .. }` on the model bakes it into the vertex colors | The same |
| Per-pixel lamps | 4 per vertex | 2 per vertex |
| A projected decal | Yes | Yes, CPU draws of at most 64 triangles; or `Burn` |
| Painted masks | A copy of the model per mask | The same |
| Foliage | Merged patches, 3,000 triangles (New 3DS 6,000) | Merged patches, 1,000 with the Expansion Pak, **none without**. The ceilings are estimates |
| Merged and proxies | Decided for the console; merged where it lowers the cost | A piece with an edge past 3 m joins nothing |
| `lod` | Its own distances: `platforms: (n3ds: Some(At(25.0)))` in the level | The same; the light model from the start is usual |
