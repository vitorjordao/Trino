# Elbow and knee

Pictures: `docs/art/topology/elbow.png`, `docs/art/topology/knee.png`.

| | PC, Web | 3DS | N64 |
|---|---|---|---|
| Rings at the joint | 3 | 2 | the end hides in the neighbor |
| Around the limb | arm 12, leg 16 | 6, 8 | 5 |
| Forearm between elbow and wrist | 4 rings, for the twist | 1 | none |

- **The middle ring is on the joint,** the others 2 to 4 cm away, closer together on the
  side that folds: the inside of the elbow, the back of the knee.
- The outside of the bend keeps its corner: move the outer vertices of the middle ring 3 to
  5 mm out (the bone of the elbow, the kneecap).
- **A small bend at rest,** 3 to 5°, in the direction it folds. Two-bone IK needs it.
- **The floor is known.** Skin shared half and half by two joints keeps `cos(angle / 2)` of
  its distance from the axis: 71 % at 90°, half at 120°. With three rings and that number
  reached, more loops won't help. A helper joint or a smaller range will.
- The forearm's twist spreads over its rings. With one ring at the wrist it winds like a
  sweet's wrapper.
