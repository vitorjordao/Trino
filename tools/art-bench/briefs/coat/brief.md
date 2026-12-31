# Brief: Coat on a given body (`coat`)

Build a **knee-length open-front coat** with collar and sleeves fitted onto the provided adult body (`given/body.blend`, built from `tools/blender/body_tools.py`), in one session.

## Given input

- Open `given/body.blend` (object `given_body`, adult full tier, standing on `Z = 0.0` up to `Z = 1.76 m`, facing `-Y`).
- Do **not** deform or move `given_body`. Keep `given_body` visible in `out/model.blend` so fit and clearance can be inspected, and export **only the coat mesh** to `out/model.glb`.

## Shape and fit

- **Style:** tailored coat with a standing or turned collar, sleeves following the arms down to the wrists, open front lapels, subtle hem flare and vertical folds reaching mid-thigh/knee (`Z ≈ 0.55..1.48 m`).
- **Clearance:** wraps cleanly outside `given_body` everywhere (shoulders, chest, armpits, elbows, waist, hips) with zero body poke-through and outward-facing normals (no inside-out shell).
- **Color:** vertex-colored fabric (distinct outer coat color, lapel/trim accent, darker lining/folds in `COLOR_0`).

## Profile and budget

- **Topology profile:** `bends` (deforms across shoulders, elbows, waist and coat tails).
- **Triangles:** at most **2 000** triangles for the exported coat in `out/model.glb` (at least 160).
- **Parts:** up to 4 (coat shell plus optional buttons/belt, or 1 merged mesh).
- **Quads:** **yes** — clean quad loops matching the shoulders, elbows and hem rows (at least 85 % quads in `.blend`).
- **Joints:** up to 24 (static or weighted to humanoid/tail joints).

## Outputs (required exact paths)

- `out/model.blend` — contains `given_body` (untouched) and the finished coat object.
- `out/model.glb` — exported coat mesh alone (Y-up, vertex colors active, meters).
