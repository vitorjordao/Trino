# Bodies that are not a person

The rules don't change: parts with borders, rings that turn into rings, poles where nothing
bends. The counts and the order do. Tools: `Quads`, `_tube`, `_ellipse`, `_hole_loop`,
`cap` and `reduce3` of `body_tools.py`.

**Four legs (dog, horse, boar).**
1. The trunk lies along Y: rings from the chest to the rump, as many as a person's torso.
   The spine bends up and down: spread the rings evenly.
2. Each leg leaves through a hole low on the side, like an arm; the border is the leg's own
   count. Between the front legs and between the hind legs one strip closes the belly.
   Unlike a human 45° arm, the leg hangs straight down at rest: the top of the side hole
   becomes the **outer** side of the leg and the bottom becomes the **inner (chest)** side.
   Keep the first shoulder ring clear of the ribcage wall so the armpit never steps upward,
   and blend one ribcage ring around the hole into the scapula so scapula motion glides
   instead of folding the hole's back edge.
3. **The joints are not where they seem.** What looks like a knee bent backward on a hind
   leg is the heel. From the body down: hip, knee (inside the flank), heel, toes. Three
   rings at each. In front: shoulder blade, elbow (against the chest, already bent ~35–40°
   at rest), wrist (carpus, bends backward), toes. Front legs barely twist: 2–3 forearm
   rings for taper are enough, not 4 for twist.
4. The neck is a tube with rings that lean from the withers to the jaw. The head's hole for
   the mouth is long: the corners reach under the eyes.
5. Tail: a tube of 6, rings close together at the root.
6. **Checks for non-humanoids:** `body_tools`, `rig_tools.humanoid` and the default
   `humanoid.rom.ron` are for people only. Write a `<creature>.rom.ron` (modeled on
   `crates/asset-pipeline/src/bend/humanoid.rom.ron`, counting `max_deg` from the standing
   rest bend) and run `cargo xtask model bend <model> --platform pc --range <creature.rom.ron> --sheet out.png`.
7. N64, rigid parts: trunk 1 or 2, neck and head 1 or 2, each leg 2 or 3, tail 1. A dog fits
   in 400 triangles with 5-sided legs.

**A bird.** A wing is an arm whose hand is one long finger. Feathers are cards or paint.
**A creature with no joints** (a slime, a ghost): even rings from the ground up, and
nothing else; move it with a few joints along its height.
