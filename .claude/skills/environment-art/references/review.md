# Judging your own pictures

Make the same pictures every time: each player camera at full size on the PC, one on the N64,
the plan, and the silhouette. Then go down the list **with the picture open**. Write what you
found before you fix anything.

## The list

| Ask | Look with | If it fails |
|---|---|---|
| Does the black shape alone say what it is, and which one it is? | Blender: `view_mode("silhouette")` + `turntable` (`silhouette.png` of `cottage.py`), from the floor up | Roof angle, eaves, chimney, height: not texture |
| Is there a long straight line? | `scene shot` at full size; follow the ridge, the eaves, the foot of the wall | Bend it (`age`), break it with a post, or let something cross it |
| Is the same stone, stain or plank twice in view? | `scene shot` from the furthest camera; squint | Turn the copy, tint it, put something in front, or a bigger repeat |
| Are two neighbours the same house? | The `plan` camera, then the street camera in grey | Height, turn, roof color, door side |
| Do two surfaces side by side have different pixel sizes? | `scene shot` at 1 to 2 m from the join; compute px/m (stage 5) | One density; fix the UVs, not the texture |
| Does a house float, or does the ground cut into it? | `physics query <scene> --drop x,20,z` at the corners; `scene shot` from downhill | Longer foundation, or move the floor |
| Is there a seam at a corner, or a flicker? | `scene shot` at the corner, then 20 cm to the side: what flickers changes | A post over it, UVs that run around, no two faces in one plane |
| Is there a hole, or a face missing? | `orient.png` (`orient_mode`): red from outside; `model inspect --topology` | Turn the face, close the border |
| Does the relief show? | Two hours of sun (stage 9) | The sun is behind the camera, or the relief is only painted |
| Is the nearest thing the best made? | The `door` camera | Move work from far to near |
| Does the wall meet the ground with a clean line? | `scene shot` at the foot | Dirt in the vertex color, stones, a plank |
| Is the inside another place? | The `inside` camera; then the door from outside | Its own lamp, darker, one lit thing |
| Does it still read on the N64? | `scene shot --platform n64` | The blockout: outline and two values |
| What does it cost, and where? | `scene budget`, `assets report`, `texture report` | `decisions.md`, tables 2 and 6 |

## More eyes

| You need | Today |
|---|---|
| The sun's shadow in pink | `TRINO_SHADOWS=debug cargo xtask scene shot ..`; `off` takes it away |
| Is a dotted line of light under an eave or along a joint the shadow's edge, or a hole? | `TRINO_SHADOWS=off`: if it goes, it is the shadow's. Darker vertex color there hides it. If it stays, overlap the parts |
| The shade in corners alone | `scene shot .. --view occlusion`; the Scene view's AO menu in the editor |
| Depth, normals, wire of a model | Blender: `view_mode("depth")`, `"normals"`, `"wire"` |
| The game's own buffers (base color, normals, depth, gloss, metal, occlusion, masks, wire, texel density) | `cargo xtask scene shot <scene> --view normals`, with `--probe x,y --json` for the values. `--view density` paints each surface against the `[art]` target; `model inspect` gives the spread per model |
| What is one draw call, and what is shaded twice | `--view batches` (copies merged into a call share a color) and `--view overdraw` |
| Which level of detail each thing shows | `--view lod` |
| The march of a parallax surface | `--view steps` |
| Kit parts that don't meet | `cargo xtask kit check <name>`, `kit stress <name> --out sheet.png` |
| A number for a length or a gap | `measure_tools.py`: `gap`, `section`, `distance`, in centimetres |

The scene player has a window and takes no picture of itself. With no desktop, run it inside
`gamescope --backend headless -W 1280 -H 720 -- <script>`, where the script starts the player in
the background, waits, and calls `gamescopectl screenshot /full/path/x.png`.
The first play of a fresh project shows no decals and no painted masks (the log says `scene:
products not made`): run it a second time.

## How to say it

One line for each finding: **where, what, how much**. "The left eave is a ruled line for 6 m"
can be fixed. "The house looks fake" cannot. Fix the largest first; then take all the pictures
again, because a fix moves the next finding.

If everything passes and it still looks dull, the cause is almost always one of three: no
difference of height, no difference of light, or no reason for the place to be there. All
three belong to stages 0 and 4.
