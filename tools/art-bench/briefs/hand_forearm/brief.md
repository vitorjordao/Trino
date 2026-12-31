# Brief: Hand and forearm (`hand_forearm`)

Build a single adult left **hand and forearm** (from elbow to fingertips) in Blender for Trino's PC/Web tier, in one session.

## Shape and placement

- **Extent:** ~0.46 m total length, standing upright along `+Z`: elbow opening at `Z = 0.0`, wrist around `Z = 0.27 m`, fingertips reaching `Z = 0.46 m`.
- **Orientation:** palm facing `-Y` (Blender Front view = Trino `+Z`), thumb on `+X`, fingers slightly relaxed and separated so each digit reads cleanly in silhouette and wireframe.
- **Details:** believable forearm taper into wrist, thumb pad and web, five distinct fingers with three-ring knuckle/finger bends and three-ring wrist bend.
- **Color:** neutral skin vertex colors (clean `COLOR_0` attribute, linear values).

## Profile and budget

- **Topology profile:** `bends` (PC/Web bending mesh).
- **Triangles:** at most **1 600** triangles after export (at least 120).
- **Parts:** **1** continuous mesh (no stray loose pieces; elbow cap may be closed cleanly or kept tidy).
- **Quads:** **yes** — clean quad edge loops across wrist, palm, thumb root and every finger joint (at least 85 % quads in `.blend`).
- **Joints:** up to 24 (static mesh or rigged with clean weights).

## Outputs (required exact paths)

- `out/model.blend` — the Blender scene containing the final mesh.
- `out/model.glb` — the exported glTF binary (Y-up, vertex colors active, meters).
