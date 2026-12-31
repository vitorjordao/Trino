# Brief: Leather ankle boot (`boot`)

Build a single adult left **leather ankle boot** in Blender for Trino's PC/Web tier, in one session.

## Shape and placement

- **Extent:** ~0.28 m heel-to-toe along `Y`, ~0.22 m tall along `Z`, sole flat on `Z = 0.0`, centered near `X = 0`, `Y = 0`.
- **Orientation:** toe pointing `-Y` (Blender Front view = Trino `+Z`), heel toward `+Y`, asymmetric left-foot last (arch on the inner `-X` side, fuller outer `+X` side).
- **Details:** defined sole with heel block and welt lip, rounded toe cap, instep crease, ankle cuff with thickness, lace tongue area.
- **Color:** vertex-colored (dark sole, warm leather upper, subtle wear/shading in `COLOR_0`).

## Profile and budget

- **Topology profile:** `bends` (deforms cleanly at ankle and ball of foot).
- **Triangles:** at most **1 200** triangles after export (at least 80).
- **Parts:** **1** closed mesh (or clean cuffed interior; no stray islands).
- **Quads:** **yes** — clean edge loops around the ankle and across the forefoot bend (at least 85 % quads in `.blend`).
- **Joints:** up to 4 (static or rigged).

## Outputs (required exact paths)

- `out/model.blend` — the Blender scene containing the final mesh.
- `out/model.glb` — the exported glTF binary (Y-up, vertex colors active, meters).
