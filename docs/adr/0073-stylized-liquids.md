# ADR 0073: Stylized liquids — one mask read several times and cut into flat tones, in one pass

Status: accepted for the type, the CPU reference and authoring (December 2026, #259). The GPU
path is the next step: until it lands, every target draws a liquid as its mean color.

## Context

Slime, lava, cartoon water and waterfalls are often drawn as flat bands of color: one mask is read
several times, each read runs its own way, the reads are added and multiplied, and the sum is cut
into two or three tones with foam and streaks on top. No surface of the engine does it in one draw:

- `uv_scroll` (ADR 0066) moves one texture by one offset;
- the surface layers (ADR 0047) cover, lighten or multiply, and do not move on their own;
- `Water` (ADR 0015) mixes two layers without a cut and lights them as real water.

The way around it is render targets and dynamic meshes, which sends every vertex again for every
pass.

## Decisions

### 1. A draw names its liquid in the field it names its layers

`ModelParams` is held by every draw, every `EntityStore` slot and every triangle binding of the
consoles; ADR 0047 measured that the base N64 has no room for four more bytes in it. Its padding is
used up, so a new `u16` would cost four.

A liquid and a set of layers both replace what a draw does with its texture, so a draw has one or
the other. `ModelParams::layers` therefore names either: `Renderer::liquid(&Liquid)` interns the
liquid as `surface_layers` interns a set, and hands out a `LayersId` with the top bit set
(`LayersId::of_liquid`). **The size of `ModelParams` does not change, and a draw without a liquid
runs the code it ran.**

Considered:

- **A field of its own** (`Option<Liquid>`, a reference or an id): 140, 8 or 4 bytes per draw.
- **A table set every frame**, as the lights are: a scene's liquids and a game's own would need to
  agree on the places in it. Interning by value needs no agreement.
- **A draw call of its own**: every wrapper (instances, submeshes, stereo, targets) would need its
  twin.

### 2. Fixed meanings instead of a graph

The mask's channels, the reads and the vertex color have fixed jobs, and the material sets numbers:

| | |
|---|---|
| Mask R, G, B | veins (thin lines), body (soft relief), streaks (long lines) |
| Reads 0 and 1 | the surface: bodies are added, veins multiplied |
| Reads 2 and 3 | the streaks, and where they show; not read when there are none |
| Vertex R, G, B, A, when `painted` | foam, turbulence, speed (128 = the liquid's), cut |

A general matrix (every channel of every read into every result) is some hundred numbers nobody can
author, and costs its full sum on every pixel.

Unpainted, the vertex color tints the draw as always. Painted, it tints nothing: on a target
without liquids give such a mesh a platform variant with its own colors.

### 3. The clock keeps its precision; a varying speed shears

`Liquid::clock` works out each read's offset in `f64`, once per draw, and drops whole repeats. A
piece at speed 1 is therefore as sharp after hours as at the start.

A vertex speed other than 1 takes its share of everything that ran. Where the speed **changes
along** a piece, neighbouring points drift apart a little more every second: the picture shears
without end. That is what a per-vertex speed means, not a rounding error. Pieces that stay on the
screen for minutes should put the change in their texture coordinates, which stretch once. Reading
the mask at two phases and fading between them would bound it for twice the reads; it is left out
until something needs it.

### 4. Quantized, so that it can be a key

`Liquid::pack` is 140 bytes: weights and cuts in hundredths, the reads' factors in thousandths, the
scale and the speed as they are. The renderer's table keys on it and draws what it unpacks to, so a
liquid from code, from a material file and from a baked scene is the same one.

### 5. Scenes store it where submesh surfaces are

A node of a baked or exported scene has a 164-byte block for the surfaces of its submeshes (ADR
0059), by reference. A liquid is a whole model's, so it takes the same block, marked by its first
byte. `SceneNode` does not grow. Such a scene is TSCN **v15**: an older reader would take the block
for an empty list and draw nothing.

`SceneNode::params` holds the plain form, so what doesn't know about liquids draws the mean color
rather than nothing. The consoles' bakes and exports store only that, and `draw_nodes` has no code
for liquids there.

## Consequences

- The consoles, and every draw without a liquid, are as they were.
- `LayersId` is 15 bits of layers and 15 of liquids.
- A game that draws nodes itself (an `EntityStore`) asks for the id once:
  `node.liquid().map(|l| l.over(renderer, &node.params))`.
