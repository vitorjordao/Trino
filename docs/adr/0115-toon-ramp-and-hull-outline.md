# ADR 0115: Stylized toon shading — bands of light and normal-extruded hull outlines

Status: accepted (December 2026, #400, #190 item 2): core reference, TMDL `TOON`, PC and Web
per-pixel bands and inverted-hull outlines, `material.ron`, TSCN v21, editor inspector, and
optional console baked hull (`outline_hull`).

## Context

Stylized characters rely on two visual elements that smooth Gouraud shading and bounding-sphere
outlines (`access::Outline`) do not provide:

1. **Bands of light**: a stepped diffuse transition between lit color and a tinted shadow color,
   with a per-vertex threshold bias (`_RAMP`) so areas such as a neck or under-chin stay in shade.
   The sun (after its shadow) and local lamps must sum before the ramp cuts them, so light sources
   meet in a single clean edge rather than producing two overlapping steps.
2. **Consistent-width outlines along normals**: `access::Outline` scales the whole mesh around its
   bounding sphere, which is ideal for high-contrast accessibility on every target including the N64
   and 3DS, but shifts outstretched limbs and varies widely with distance. Stylized character lines
   instead draw an inverted hull pushed along smooth normals in clip space, scaled to picture height
   with near/far clamps and per-vertex line weights (`_LINE`, zero at eyes and mouth).

## Decisions

### 1. Interned `ToonSurface` in `ModelParams::layers`

`ModelParams` (144 bytes) and `AnimRef` do not grow. Following surface layers (ADR 0047) and
stylized liquids (ADR 0073), `Renderer::toon(&ToonSurface) -> LayersId` interns a quantized
`ToonSurface { ramp: Option<Ramp>, outline: Option<HullOutline> }` by value (17-byte `pack()`
key) and returns a `LayersId` tagged with `LayersId::of_toon` (using bit 14, disjoint from
`LayersId::of_liquid`'s bit 15). `Renderer::toon` has a default no-op implementation returning
`LayersId::NONE`, so `GAME_API_VERSION` does not bump and console backends add no code.

`trino_core::toon` holds the `no_std` CPU references (`Ramp::mix`, `Ramp::mix_biased`,
`Ramp::shade`, `Ramp::shade_linear`, `HullOutline::px_at`, `HullOutline::offset`). Where
`Caps::toon` is false (N64, 3DS, and the PC's console sim profiles), `Renderer::toon` returns
`LayersId::NONE` and draws stay plain.

### 2. Optional TMDL `TOON` section

Custom glTF attributes `_RAMP` and `_LINE` (`Semantic::Extras("RAMP" | "LINE")`, floats `0..=1`
or bytes `0..=255`) bake into an optional TMDL section `TOON` on PC and Web only:

- `flags: u32` (`TOON_FLAG_NORMALS = 1` when smooth normals follow)
- `vertex_count * [ramp_bias: u8, line_width: u8]` (`128` = neutral bias, `255` = full line width,
  `0` = zero outline at eyes and mouth)
- Optional `vertex_count * [nx: i8, ny: i8, nz: i8]` (snorm8 welded smooth normals) written ONLY
  when `[models.*] outline_normals = true`.

Smooth normals are computed by averaging angle-weighted geometric face normals over vertices welded
at 0.1 mm, independent of artist-edited shading normals. Models without `_RAMP`/`_LINE` or
`outline_normals` emit no `TOON` section and bake byte-for-byte identically. Console bakes never
write `TOON`, and older TMDL readers skip unknown sections safely.

### 3. Bands of light (PC and Web)

Per-pixel diffuse sums the sun term (with sun shadow visibility in the linear-light tier) and
every reaching local lamp's intensity-weighted `n · l` first, then evaluates `toon_ramp_mix` with
a smoothstep of half-width `soft` around `at - bias`. Evaluated identically on both GPU T&L and
CPU T&L fallback paths, in both base and linear-light tiers, with HDR, MSAA, and linear-blend
twins (`toon::ToonPipes` via `Family`, `pipes::render`, `precompile::JobKind::Toon`).

### 4. Inverted-hull outline (PC and Web)

When a `ToonSurface` enables `outline` (`px > 0`), the renderer emits one extra opaque draw of the
same mesh (same pose, instancing, submesh, no shadow cast), culling front faces (`cull_mode: Front`,
`depth_compare: Less`, `depth_write_enabled: true`). The vertex stage (`toon_outline.wgsl`) skins
the welded smooth normal (or falls back to the mesh normal), transforms it into view space
(handling uneven scale and mirroring), and adds `HullOutline::offset` to `clip.xy`:

- Scales linearly with `screen_h / 1080.0`.
- Applies a gentle perspective factor `1 + 0.12 * (2 / z - 0.5)` (~11 % spread from 2 m to 20 m),
  clamped between `min_px` (far anti-shimmer floor) and `max_px * max(scale, 1)` (near anti-blob
  ceiling), then multiplied by per-vertex `_LINE` so `0` always yields exact zero.
- Uses 10 vertex attributes (`0..=9`) across buffers 0..2 so WebGL2's 16-attribute limit is never
  exceeded.
- Unlit color with fog (encoded in base tier, linear-mixed and encoded in linear tier, decoded by
  `blend::twin` under `LinearBlend::scene`).
- The CPU T&L fallback (`cpu_tnl::JobKind::HullOutline`) runs the same math and emits back-face
  `ScreenTri`s before the main draw.

### 5. Authoring, TSCN v21, and console baked hull

- `material.ron` accepts bare `ramp: (shade: "#b98a8f", at: 0.45, soft: 0.03, bias: Vertex)` and
  `outline: (color: "#2a1c20", px: 1.5, width: Vertex)` (hex `#rrggbb` or `(r, g, b)` triples;
  serialized bare with `serialize_with` so round-trips stay valid).
- Resolved scenes populate `DrawItem::toon` on PC and Web only; console bakes/exports omit it.
- Scenes containing a toon surface write `TOON_BLOCK = 0xFD` in the surfaces section and bump TSCN
  to `TSCN_TOON_VERSION = 21` (v19 layout; v20 is the alpha cutoff's, ADR 0085 §6). The block
  also holds the material's `alpha_cutoff`, so hair cards can be toon shaded;
  such a draw takes the bands and no outline (the hull has no texture, so it would draw the card,
  not the hair). Scenes without toon keep their exact previous version
  and bytes.
- Consoles can opt into a static baked hull via `[models.*] outline_hull = { width_cm = 0.8,
  color = [r, g, b] }`, which appends a reversed-winding shell pushed along welded smooth normals
  into N64/3DS blobs as ordinary triangles (preserving rigid/smooth joint bindings and counted by
  `model inspect`), while PC/Web ignore it and draw the runtime hull.

## Verification

- `crates/core/tests/toon.rs`: CPU references (`Ramp`, `HullOutline`), packing/interning,
  `ModelParams` size invariant, `Caps::toon`, `SceneNode::toon`, TMDL `TOON` parsing/rejection.
- `crates/asset-pipeline/src/model.rs`: welded smooth normals ignoring edited shading normals,
  `outline_hull` shell triangles/joints, PC/Web vs console `options_for`.
- `crates/scene/tests/toon.rs` & `tscn_ladder.rs`: bare `material.ron` hex round-trip, validation,
  TSCN v21 ladder, console omission, codegen.
- `crates/render-wgpu` `webgl2_shaders_translate_to_glsl_es_300`: every toon ramp and outline
  shader and its `blend::twin` translates to GLSL ES 3.00.
- `crates/platform-pc/tests/toon.rs`: GPU vs CPU ray-cast reference (`<= 2/255`), one-edge
  sun+lamp test, GPU vs CPU oracle across base/linear/HDR/MSAA/blend/fog/pose/instancing/submeshes,
  `_LINE=0` mask, 2 m..20 m width spread `< 25%` beside `access::Outline`, #190 item 2 mid-clip
  pulsing outline goldens (`access::draw_outlined` PC & N64 + `HullOutline`), off = byte-identical,
  `PrecompileRequest::with_toon`, and 20-character ignored benchmark.
- `examples/castle64/src/selftest.rs::toon` + `xtask/tests/engine_checks.rs`: native-only selftest
  step probed on both GPU and CPU paths.
