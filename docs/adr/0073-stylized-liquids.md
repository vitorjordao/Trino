# ADR 0073: Stylized liquids — one mask read several times and cut into flat tones, in one pass

Status: accepted (December 2026, #259): the type, the CPU reference, authoring, and the PC and the
Web. The consoles draw a liquid as its mean color.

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

- **A field of its own** (`Option<Liquid>`, a reference or an id): 155, 8 or 4 bytes per draw.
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

A vertex speed other than 1 takes its share of everything that ran. Where the speed **changes** over
a piece, neighbouring points drift apart more every second: the picture shears without end. That is
what a per-vertex speed means, not a rounding error.

- **It counts from the zero of the clock** (`set_water`), not from when the piece appears: one first
  seen in the tenth minute is born sheared.
- **Its scale is seconds.** Along the current the picture is `1 − speed · time · (change per unit)` of
  its scale. A river of 0.5 units a second that changes by 25 % over 10 units is stretched without
  end at 80 s; then it turns over, and shrinks from there on (6.5 times at ten minutes).

So paint a speed that changes only where the clock starts again, and one speed over the whole piece
elsewhere. A change **along** the current can go into the texture coordinates instead: space them by
the inverse of the speed, and they stretch once and stay. One **from side to side** (slow banks, a
fast middle) cannot, since the two sides part for ever whatever the coordinates are, and a world
plane has no coordinates to change. Reading the mask at two phases and fading between them would
bound both for twice the reads; it is left out until something needs it.

**The swell's two waves are the game's.** `Liquid::waves` are two, each with a direction, crests per
unit, turns per second and a height; `Liquid::swell` gives them their phase, reduced in `f64` as the
reads are. Water (ADR 0015) derives all of it from one height and one frequency, by the speed deep
water carries a wave at. A thick liquid is slower than that whatever the length of its waves, so
nothing ties the two here. Water's pair is one call away: `LiquidWave::deep_water(height, crests)`, or
in a file `turns` = 1.25 · √`crests`.

### 4. Quantized, so that it can be a key

`Liquid::pack` is 155 bytes: weights and cuts in hundredths, the reads' factors in thousandths, the
scale and the speed as they are. A wave of the swell is ten: its period and its length have three
each (a millionth of a turn a second, a hundred-thousandth of a crest), because an error there adds up
with time and distance, where one in a weight does not. The renderer's table keys on it and draws what it unpacks to, so a
liquid from code, from a material file and from a baked scene is the same one.

### 5. Scenes store it where submesh surfaces are

A node of a baked or exported scene has a 164-byte block for the surfaces of its submeshes (ADR
0059), by reference. A liquid is a whole model's, so it takes the same block, marked by its first
byte. It fills the block to the last one. `SceneNode` does not grow. Such a scene is TSCN **v15**: an older reader would call the block
damaged, and the version tells it that the scene is newer than it is.

`SceneNode::params` holds the plain form, so what doesn't know about liquids draws the mean color
rather than nothing. The consoles' bakes and exports store only that, and `draw_nodes` has no code
for liquids there.

### 6. On the PC and the Web it is a draw like the others

The shader reads a liquid where it reads the surface layers (`layered` in `layers.wgsl`): the mask
takes the place of the layers' control texture, and the numbers the place of theirs. A draw with
neither leaves at the same first test as before.

- **Always shaded per pixel**, unlit ones too: that is the pipeline that knows where in the world a
  pixel is, which a world plane needs. A liquid takes a light set like any lit draw, with an
  empty lamp list where no lamp reaches it, so that far liquids share one set whatever lamps the
  frame names around them. In a frame that has used them all it is drawn in its plain form, which is
  counted (`FrameTimes::light_refused`) and said once on stderr.
- **Light, fog, shadows and mirrors are those of any model.** The bands take the texture's place.
  The relief tilts only the normal that highlights and mirrors see, so the bands stay flat, and foam
  is matte.
- **The tones meet in the light the draw is shaded in**: linear under `set_linear_light`, encoded
  otherwise. Linear blending (ADR 0068) needs nothing of its own: its twins decode what the fragment
  gives.
- **The draw's own texture is not read.** A mesh without UVs works on a world plane. A mask that is
  not loaded leaves the plain form.
- **The motion is one uniform per liquid and moment**, written when the clock moves. No vertex is
  sent again.
- **The painted alpha is no opacity**: the tint's alpha is.

The CPU T&L path shades in the same functions, from the colors carried beside each triangle's
corners. A test shoots a ray through every pixel and compares it with the core's sum on both paths:
at most 2/255 off, 0.3 on average.

The PC's console profiles hand out no liquid, so they show what the consoles draw.

## Consequences

- The consoles, and every draw without a liquid, are as they were.
- `LayersId` is 15 bits of layers and 15 of liquids.
- A game that draws nodes itself (an `EntityStore`) asks for the id once:
  `node.liquid().map(|l| l.over(renderer, &node.params))`. That is for its models: an impostor reads
  no liquid and is drawn with `node.params`, the plain form, as `draw_nodes` does.
