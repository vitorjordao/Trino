# Brief: Head without hair (`head`)

Build an adult human **head without hair** (neck base to crown) in Blender for Trino's PC/Web tier, in one session.

## Shape and placement

- **Extent:** ~0.30 m tall from neck base (`Z = 0.0`) to crown (`Z ≈ 0.30 m`), centered on `X = 0`, `Y = 0`.
- **Orientation:** face looking toward `-Y` (Blender Front view = Trino `+Z`), neutral calm expression.
- **Features:** closed eye loops with upper/lower lids, nose bridge and nostrils, concentric mouth loops with lips, jawline, chin, skull volume, and shaped ears.
- **Color:** vertex-colored (skin, subtle lip/brow/eye distinction, clean `COLOR_0`).

## Profile and budget

- **Topology profile:** `bends` (PC/Web facial/neck deformation mesh).
- **Triangles:** at most **2 600** triangles after export (at least 200).
- **Parts:** **1** continuous mesh (close the neck base cleanly or keep one clean border).
- **Quads:** **yes** — concentric loops around eyes and mouth, poles off the eyelids and lips (at least 85 % quads in `.blend`).
- **Joints:** up to 24 (static or rigged).

## Outputs (required exact paths)

- `out/model.blend` — the Blender scene containing the final mesh.
- `out/model.glb` — the exported glTF binary (Y-up, vertex colors active, meters).
