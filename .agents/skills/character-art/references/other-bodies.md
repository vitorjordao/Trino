# Bodies that are not a person

The rules don't change: parts with borders, rings that turn into rings, poles where nothing
bends. The counts and the order do. Tools: `Quads`, `_tube`, `_ellipse`, `_hole_loop`,
`cap` and `reduce3` of `body_tools.py`.

**Four legs (dog, horse, boar).**
1. The trunk lies along Y: rings from the chest to the rump, as many as a person's torso.
   The spine bends up and down: spread the rings evenly.
2. Each leg leaves through a hole low on the side, like an arm; the border is the leg's own
   count. Between the front legs and between the hind legs one strip closes the belly.
3. **The joints are not where they seem.** What looks like a knee bent backward on a hind
   leg is the heel. From the body down: hip, knee (inside the flank), heel, toes. Three
   rings at each. In front: shoulder blade, elbow (against the chest), wrist, toes.
4. The neck is a tube with rings that lean from the withers to the jaw. The head's hole for
   the mouth is long: the corners reach under the eyes.
5. Tail: a tube of 6, rings close together at the root.
6. N64, rigid parts: trunk 1 or 2, neck and head 1 or 2, each leg 2 or 3, tail 1. A dog fits
   in 400 triangles with 5-sided legs.

**A bird.** A wing is an arm whose hand is one long finger. Feathers are cards or paint.
**A creature with no joints** (a slime, a ghost): even rings from the ground up, and
nothing else; move it with a few joints along its height.
