# Brief: Handheld brass lantern (`lantern`)

Build a **handheld brass-and-glass lantern** (static game prop) in Blender for Trino, in one session.

## Shape and placement

- **Extent:** ~0.32 m tall (excluding handle arc or including a folded handle up to ~0.36 m), ~0.16 m wide, base resting flat on `Z = 0.0`, centered at `X = 0`, `Y = 0`.
- **Orientation:** front latch/hinge detail facing `-Y` (Blender Front view = Trino `+Z`).
- **Details:** flared base/oil reservoir, four corner cage bars framing a central warm-lit glass pane core, stepped chimney hood with vents, top ring/bail handle.
- **Color:** vertex-colored (dark bronze/brass frame, warm amber/cream glowing glass panels, darker base/chimney soot in `COLOR_0`).

## Profile and budget

- **Topology profile:** `prop` (static prop, closed manifold geometry, outward normals).
- **Triangles:** at most **600** triangles after export (at least 40).
- **Parts:** **1** merged prop mesh (no floating stray pieces).
- **Quads:** **no** — low-poly faceted prop geometry is fine; no holes or flipped faces.
- **Joints:** up to 2 (static mesh).

## Outputs (required exact paths)

- `out/model.blend` — the Blender scene containing the final prop.
- `out/model.glb` — the exported glTF binary (Y-up, vertex colors active, meters).
