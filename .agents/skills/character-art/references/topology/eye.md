# Eye

Picture: `docs/art/topology/eye.png` (region colors: socket, lid, eyeball).

| Loop | PC, Web | 3DS | N64 |
|---|---|---|---|
| Socket ring, on the bone around the eye | 12 | none | painted |
| Lid crease | 12 | none | painted |
| Lid edge, and its thickness turned inward | 12 + 12 | painted | painted |
| Eyeball, a separate closed sphere of quads | 96 faces | painted, or a disc | painted |

- **Where the poles sit:** the four corners of the hole in the face's grid (5 edges each),
  on the brow bone, the temple, the cheek and beside the nose. No pole on a lid.
- **The lid lies on the ball.** Compute its depth from the ball's center and radius
  (+1 to 2 mm), never by eye. A lid turns around that center when it blinks, so it must
  keep the ball's curve from the open edge to the closed one.
- **Inner thickness:** the edge turns 2 to 3 mm inward, or the eye looks cut from paper.
- The lid's outer corner sits a little higher than the inner one. The upper lid is rounder.
- **A stylized eye is another shape, not a bigger one:** a flat or shallow disc instead of
  a ball, with the socket ring as large as the drawn eye. Decide at the sheet.

Breaks without it: gaps at the corners when it blinks, a ball that cuts through the lid,
eyes that look glued on.
