# Brief: Five-part N64 person (`person_n64`)

Build a **five-part Nintendo 64 character** in Blender for Trino's N64 tier, in one session.

## Shape and placement

- **Extent:** ~1.70 m tall, feet resting flat on `Z = 0.0`, centered at `X = 0`, `Y = 0`.
- **Orientation:** facing `-Y` (Blender Front view = Trino `+Z`), character's left at `+X`.
- **Five rigid parts:**
  1. `torso` (trunk, neck, and head combined as the root piece)
  2. `arm_l` (pivoted at the left shoulder)
  3. `arm_r` (pivoted at the right shoulder)
  4. `leg_l` (pivoted at the left hip)
  5. `leg_r` (pivoted at the right hip)
- **Joint tuck:** tuck the upper ends of arms and legs slightly inside the torso so no gaps open when limbs swing in a walk cycle; keep outward-facing normals everywhere a camera can see.
- **Color:** bold N64-readable vertex colors (skin, hair, tunic/shirt, trousers, boots in `COLOR_0`).

## Profile and budget

- **Topology profile:** `rigid` (N64 rigid-part character).
- **Triangles:** at most **350** triangles total after export (at least 60).
- **Parts:** **5** rigid parts (`torso`, `arm_l`, `arm_r`, `leg_l`, `leg_r`).
- **Quads:** **no** — low-poly faceted N64 geometry is expected; drop buried faces.
- **Joints:** up to 6 (5 parts, optionally under a root).

## Outputs (required exact paths)

- `out/model.blend` — the Blender scene containing the 5 rigid parts.
- `out/model.glb` — the exported glTF binary (Y-up, vertex colors active, meters).
