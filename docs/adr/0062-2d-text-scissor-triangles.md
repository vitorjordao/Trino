# ADR 0062: per-glyph text, a 2D scissor and 2D triangles

Status: accepted (December 2026). Issue #196. No format changes: five defaulted `Renderer`
methods, three `Caps` fields and a few plain types, so the game-api version stays (a new method
with a default does not change the dylib's ABI). The number of this ADR may change if another
PR takes it first.

## Context

2D was sprites, rectangles and whole strings. A title whose letters tilt and bounce, a list
that scrolls inside a frame and a panel that isn't a rectangle had no path: a game could not
reach the glyph table, nothing clipped, and the only triangles were 3D ones.

## Decisions

### 1. Glyphs are handed out, not allocated

`trino_core::text::place` walks a string like the layout does and calls a closure with one
`PlacedGlyph` each: character, atlas region, position, size, advance, and its index, line, word
and the line's word count (what spreading the space between words needs). No list, no alloc.
`Renderer::text_glyphs` does it with a renderer's font.

`draw_text_fx` draws that text with a `TextFx` (turn the block about an origin, outline) and a
closure that returns each glyph's `GlyphPose` (offset, turn, scale about its center). It is a
separate method with a separate struct: `TextParams` keeps its three fields, so existing
struct literals compile and `draw_text`, and the console code behind it, are untouched.
`place` repeats the layout walk instead of extending it for the same reason; a test holds the
two to the same positions.

### 2. The outline is eight offset copies

Every glyph is drawn eight times, moved by the width in the eight directions, all copies under
all letters so an outline never covers a neighbor. It needs no second atlas and no shader, works
on any bitmap font, and costs eight more sprites per glyph. A thick outline on a thin font shows
the eight steps; a distance-field atlas would fix that and is a different feature.

Translucent, the copies cannot be blended one by one: eight layers at 25% cover 90%, so a
fading title would show its outline through the letters and keep a solid rim until the end.
While the text's or the outline's alpha is under 255 the renderer draws the copies twice, in
the frame's own alpha channel and nothing else: first every copy writes how much of what is
behind its pixel keeps (the glyphs after the outline), then the glyphs and the outline paint,
each pixel once. No extra target or pass, so it sorts with the other 2D. The limit: a texel is
covered or not (half alpha up), so an antialiased font's edges harden while it fades.

### 3. The scissor replaces, it does not stack

`set_scissor(Some(rect))` sets the rectangle every following 2D draw is cut to; `None` lifts it.
A nested clip is the caller's: read `scissor()`, set the `Rect::intersection`, put the old one
back. A stack would need storage in every backend and an answer for unbalanced pops. It is
cleared at `begin_frame`, when a render target opens or closes and on a screen switch. The 3D is
not clipped. The PC and the Web record the rectangle with each draw and map it to the pass's
pixels, so it holds under a render scale.

`Scroll` now draws a partly visible child under a scissor, on the renderers that take it, and
the pointer reaches the part that shows. A click or hover there focuses the child without
scrolling it into view, which would move it from under the pointer (the pad still scrolls what
it focuses). `rect_of_item` keeps answering `None` for such a child, since its callers draw and
hit-test the whole rect; `rect_and_clip_of_item` gives the rect and the box it shows in, for art
drawn over a row (scissor it) and a game's own tap targets (intersect them). `solid-eleven`
uses it for both.

This changes what a screen looks like: where a box cut a row, the row used to be absent and now
shows in part, with whatever a game draws over it only if the game asks for the clip.

### 4. 2D triangles go through the 2D list

`draw_triangles_2d(texture, &[Vertex2d])` takes screen-space corners with a texel and a color
each. It is recorded in the same list as sprites and text, so paint order is submission order,
with no depth test, either winding and the scissor. Untextured triangles sample the same white
texel `fill_rect` uses.

The flash monitor (issue #66) counts the untextured ones as it counts `fill_rect`: what a call's
triangles show of the screen, their corners' colors averaged. Overlapping triangles count twice,
which errs on the side of a warning.

### 5. The consoles declare it instead

`Caps::text_effects`, `scissor` and `triangles_2d` are true on the PC and the Web and false on
the N64 and the 3DS (and on the PC's console profiles, which must draw like the console). There
`draw_text_fx` draws the plain text, the scissor is ignored and triangles draw nothing.

Both consoles have the hardware (a scissor register, rotated sprites, triangles). It is not
wired because on a 4 MB N64 code is memory and the image is at the limit (issue #210): the
console path had to cost as little as possible. The scroll clipping is compiled out of the
console builds for the same reason.

## Consequences

- A game asks `Caps` before building a layout that depends on clipping or triangles.
- A renderer that wraps another must forward the five methods, or the wrapped one draws plain
  text and clips nothing (`Scroll` checks that the scissor was taken before drawing a row it
  would have to cut).
- Follow-up: the console backends (BACKLOG).
- One rasterizer measured doesn't keep the scissor exactly: lavapipe in Mesa 25.2.8, in a
  multisampled pass, paints half the samples of one pixel past a left or top edge that is not
  a multiple of 64. Plain wgpu shows it too; it is exact there without MSAA, and with it on
  lavapipe in Mesa 26.3.2 and on a RADV GPU (Mesa 26.3.2). It is the rasterizer's, so the
  renderer does not clip again in the shader for it: the scissor test probes the adapter in
  plain wgpu and allows that pixel only where the probe finds it.
