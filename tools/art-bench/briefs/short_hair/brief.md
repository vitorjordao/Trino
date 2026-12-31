# Brief: Short hair style on a given head (`short_hair`)

Build a **short layered hair style** fitted onto the provided adult head (`given/head.blend`, built from `tools/blender/body_tools.py`), in one session.

## Given input

- Open `given/head.blend` (object `given_head`, adult full tier, standing in body coordinates around `Z ≈ 1.45..1.76 m`, facing `-Y`).
- Do **not** deform or move `given_head`. Keep `given_head` visible in `out/model.blend` so fit and clearance can be inspected, and export **only the hair mesh** to `out/model.glb`.

## Shape and fit

- **Style:** short textured locks with a hairline framing the forehead and temples, neat clearance around the ears, and layered crown/nape volume.
- **Clearance:** sits outside the skull everywhere with no scalp poke-through, no bald gaps from front, side, back, or top, and no fringe covering the eyes.
- **Color:** vertex-colored hair with subtle root-to-tip / lock-to-lock tonal variation (`COLOR_0`).

## Profile and budget

- **Topology profile:** `rigid` (closed scalp cap and locks; multiple islands allowed).
- **Triangles:** at most **2 000** triangles for the exported hair in `out/model.glb` (at least 120).
- **Parts:** up to 48 lock islands (merged into one hair object or clean lock hierarchy).
- **Quads:** **yes** — clean quad strips/locks (at least 80 % quads in `.blend`).
- **Joints:** up to 8 (static or with loose-lock joints).

## Outputs (required exact paths)

- `out/model.blend` — contains `given_head` (untouched) and the finished hair object.
- `out/model.glb` — exported hair mesh alone (Y-up, vertex colors active, meters).
