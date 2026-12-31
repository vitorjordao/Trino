# Brief: Dog in rigid parts (`dog_n64`)

Build a low-poly **standing dog in rigid parts** in Blender for Trino's Nintendo 64 tier, in one session.

## Shape and placement

- **Extent:** ~0.55 m tall at the shoulder (~0.68 m to ear tips), ~0.90 m nose-to-tail, paws resting on `Z = 0.0`, centered near `X = 0`, `Y = 0`.
- **Orientation:** nose facing `-Y` (Blender Front view = Trino `+Z`), tail toward `+Y`.
- **Rigid parts:** separate articulated pieces under a root (body/torso, head with muzzle and ears, tail, and 4 legs — 7 to 12 parts max), each moving piece pivoted at its natural joint (neck, shoulders, hips, tail base) with ends tucked inside the body so limbs do not show gaps when rotated.
- **Silhouette:** unmistakable canine proportions — deep chest, tucked belly, distinct snout, perky or folded ears, angled hind legs, raised tail.
- **Color:** bold N64-readable vertex colors (coat, lighter belly/muzzle, dark nose/eyes, collar accent in `COLOR_0`).

## Profile and budget

- **Topology profile:** `rigid` (N64 rigid-part character).
- **Triangles:** strictly under **400** triangles total after export (at least 60).
- **Parts:** up to **12** rigid pieces.
- **Quads:** **no** — triangulated / faceted low-poly N64 geometry is expected; drop buried faces a camera never sees.
- **Joints:** up to 12 (rigid hierarchy or 1-weight armature).

## Outputs (required exact paths)

- `out/model.blend` — the Blender scene containing the rigid parts hierarchy.
- `out/model.glb` — the exported glTF binary (Y-up, vertex colors active, meters).
