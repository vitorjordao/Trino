# Retopology Trial: Wrapping Our Base Body vs. QuadriFlow (Issue #402)

Dense meshes from sculpting, voxel remeshing, or 3D generation carry the silhouette we want
without the edge loops a character needs to bend or emote. This trial compares wrapping Trino's
own base topology (`tools/blender/wrap_tools.py`, built on `body_tools.py`) against Blender 5.2's
built-in **QuadriFlow** remesher on three shapes built locally with no downloads.

**External tools policy:** **QuadLoom** and **LCQRemesh** are third-party code and were **not**
downloaded, installed, or executed in this trial. They remain in the table below as `not run`
with their reason.

## Test shapes (built here, no downloads)

All three shapes are generated deterministically by
[`tools/blender/retopo_trial.py`](../../../tools/blender/retopo_trial.py) from a different build
(`heroic`) than the `adult` base mesh wrapped onto them:

1. **Dense head (`23 392` tris):** `body_tools.part("head", proportions("heroic", ...))` with
   loose eyeballs removed, neck capped closed, Catmull-Clark subdivided twice, and sculpted-like
   X-symmetric displacement on the brow ridge, cheekbones, jaw/chin, nose bridge, and cranium.
2. **Dense hand (`12 160` tris):** `body_tools.part("hand", proportions("heroic", hand=1.18,
   limb=1.15), side="l")` with wrist capped closed, subdivided twice, and sculpted-like knuckle
   ridges, fleshy thenar pad, and fuller fingertips.
3. **Voxel-remesh body (`81 152` tris):** overlapping humanoid torso, deltoids, limbs, hands,
   fingers, feet, and head volumes fused by Blender's Voxel Remesh (`0.0085 m`) + Smooth into a
   single watertight mesh with zero planned loops or face regions (standing in for a generated
   or DynaMesh-sculpted character).

## Results: three shapes × four ways

Measured on **Blender 5.2.3 LTS** using:
- **#392 checks:** Blender `topo_check(profile="bends")` (edge loops, poles, open borders,
  X-symmetry) and the baked engine gate `cargo xtask model inspect <glb> --topology --profile
  bends --json` (welded manifoldness, slivers, islands, doubled/inverted triangles).
- **#393 bend checks:** `cargo xtask model bend <glb> --range` (120° elbow and full humanoid
  ROM on identical smooth4 humanoid skeletons; QuadriFlow body receives weights transferred
  from Wrap so the comparison isolates topology) plus `bend_tools.bend_quads`.
- **Distance to original:** two-way surface distance (`mean / 95% / worst` in mm, excluding
  synthetic open-border caps on the head neck and hand wrist) and one-way wrap-to-target
  distance returned by `wrap()`.

| Shape | Method | #392 `model inspect` (`bends`) | #392 Blender `topo_check` | Bend / deformation (#393) | Distance to original (mean / 95% / worst, two-way) | Seconds | Human steps |
|---|---|---|---|---|---:|---:|---|
| **Dense head** (23 392 tris) | **Wrap** (`wrap_tools.wrap`, 1 810 tris / 1 450 capped skin) | **PASS** (0 findings: 0 holes, 0 slivers, 0 non-manifold) | **0 errors** (100% quads, 0.00 mm sym, eye & mouth loops intact, 24-edge neck border kept) | Concentric eye/mouth rings intact; **0 folded faces**; worst quad 21.3°–157.7° (1.1% bad) | **1.17 / 3.92 / 19.10 mm** (wrap→tgt: 0.59 / 2.47 / 7.49 mm) | 3.8 s | 1 (9 head landmarks → auto-mirrored to 11, call `wrap`) |
| **Dense head** (23 392 tris) | **QuadriFlow** (`target_faces=720`, 1 404 tris) | PASS (0 manifold/sliver findings) | **FAIL** (16.96 mm asymmetry; 0 eye/mouth loops; 0 regions; neck border lost) | No eye or mouth loops; poles cross lids and lips; cannot bind `face_tools` | 2.10 / 10.45 / 65.27 mm (QF→tgt: 2.89 / 21.87 / 65.27 mm) | 1.2 s | 1 run + full manual face re-looping, symmetry & neck-cut |
| **Dense head** | **QuadLoom** | not run | not run (external third-party code; not downloaded) | — | — | — | — |
| **Dense head** | **LCQRemesh** | not run | not run (external third-party code; not downloaded) | — | — | — | — |
| **Dense hand** (12 160 tris) | **Wrap** (`wrap_tools.wrap`, 742 tris / 754 capped skin) | **PASS** (0 findings) | **10/10 joints have 3 closed loops**; 12-edge wrist border kept; 0 folded faces (only known base thumb-root 6-pole) | 90° index bend (`bend_quads`): 0.63° mean / 87.4° max change, **0.81% bad quads** | **0.93 / 2.37 / 6.77 mm** (wrap→tgt: 0.62 / 2.01 / 5.84 mm) | 0.8 s | 1 (13 hand landmarks, call `wrap`) |
| **Dense hand** (12 160 tris) | **QuadriFlow** (`target_faces=700`, 1 024 tris) | PASS (0 manifold/sliver findings) | **FAIL** (**0 loops on 6/10 finger joints**: middle, ring, little; 1 loop + 2 forbidden poles on thumb; wrist border lost) | 90° index bend: **3.71% bad quads** (4.6× worse); 3 fingers lack bending loops | 1.34 / 4.34 / 20.66 mm (QF→tgt: 1.11 / 4.18 / 20.66 mm) | 1.1 s | 1 run + manual finger loops, 12-edge wrist & regions |
| **Dense hand** | **QuadLoom** | not run | not run (external third-party code; not downloaded) | — | — | — | — |
| **Dense hand** | **LCQRemesh** | not run | not run (external third-party code; not downloaded) | — | — | — | — |
| **Voxel body** (81 152 tris) | **Wrap** (`wrap_tools.wrap`, 6 036 tris / 5 652 skin) | **PASS** (0 findings: 0 holes, 0 slivers, 0 non-manifold) | **34/34 bend joints have ≥ 2 closed loops**; 0.00 mm sym; all 60 regions + `trino_joints` kept (`KNOWN` base palm/crotch poles only) | **120° elbow (`model bend`)**: width 0.501, area 0.502, 5 flipped, **fits to 90°**. Full ROM: knees **70°**, shoulders **67.5°** (5 flipped), hips 14 flipped, neck **0 flipped** | **1.73 / 6.01 / 41.77 mm** (wrap→tgt: 0.87 / 3.88 / 36.90 mm) | 20.3 s | 1 (23 body landmarks → auto-mirrored to 38, call `wrap`; `rig_tools.humanoid` works directly) |
| **Voxel body** (81 152 tris) | **QuadriFlow** (`target_faces=2900`, 5 026 tris) | PASS (0 manifold/sliver findings) | **FAIL** (**29/34 bend joints have 0 closed loops**; 17 forbidden poles; **40.99 mm asymmetry**; 0 regions) | **120° elbow (`model bend`)**: width 0.518, area 0.506, 7 flipped, **fits to 60°**. Full ROM: knees **35°**, shoulders **33.7°/0°** (15–16 flipped), hips **44/33 flipped** (3× worse), neck **16 flipped** | 2.11 / 7.05 / 39.02 mm (QF→tgt: 1.28 / 5.29 / 37.06 mm) | 5.9 s | 1 run + manual joint/face/hand loops, symmetry & weight painting |
| **Voxel body** | **QuadLoom** | not run | not run (external third-party code; not downloaded) | — | — | — | — |
| **Voxel body** | **LCQRemesh** | not run | not run (external third-party code; not downloaded) | — | — | — | — |

*(Notes on external tools from their published papers, not verified here: QuadLoom reports 43.0%
closed-loop surface coverage via an agent skill in Blender but notes weakness on fine parts like
noses and fingers; LCQRemesh reports 36.0% of artist loops and requires a Linux conda/C++ build
with libQEx, OpenMesh, and CrossLift submodules.)*

## Edge-loop pictures

### Dense head: target vs. Wrap vs. QuadriFlow
![Dense head edge loops](head_edges.png)

Wrap preserves the concentric eye sockets, eyelids, lips, ears, exact X-symmetry, and 24-edge
neck contract while hugging the heroic sculpted proportions within `0.59 mm` mean distance.
QuadriFlow smears irregular poles (orange) across the eyelids, nose, and lips and breaks
left/right symmetry by `16.96 mm`.

### Dense hand: target vs. Wrap vs. QuadriFlow
![Dense hand edge loops](hand_edges.png)

Wrap keeps all five fingers separated with 3 closed rings per finger joint (`10/10` joints pass)
and keeps the 12-edge wrist border intact. QuadriFlow spirals across the middle, ring, and little
fingers (`0` closed loops on 6 of 10 joints) and places forbidden poles on the thumb.

### Voxel-remesh body: target vs. Wrap vs. QuadriFlow
![Voxel body edge loops](body_edges.png)

Wrap carries the shoulder cap, armpit flow, 3 elbow rings, hip/knee loops, symmetry (`0.00 mm`),
all 60 face regions, and warped `trino_joints` onto the voxel target in one call. QuadriFlow
leaves `29/34` bend joints without closed loops, breaks symmetry by `40.99 mm`, and drops all
regions so `rig_tools.humanoid` cannot weight it directly.

### 120° elbow bend: Wrap vs. QuadriFlow
![Elbow bend at 120 degrees](elbow_bend.png)

Under identical smooth4 humanoid weights, Wrap's three concentric elbow rings hold cleanly up to
`90°` (`5` flipped tris at `120°`), whereas QuadriFlow's diagonal arm edges begin flipping at
`60°` (`7` flipped tris at `120°`) and fail at half Wrap's range on the knees (`35°` vs. `70°`)
and shoulders (`0°–34°` vs. `67.5°`).

## Decision and reason

**Adopt `wrap_tools.wrap` for humanoid people and humanoid parts (head, hand, body).**

- **Why Wrap wins for people:**
  1. **Animation-ready loops by construction:** Wrap transfers Trino's proven `body_tools`
     topology—concentric eye/mouth rings, 3 bend rings per limb/finger joint, exact `BORDERS`
     edge counts (`neck=24`, `wrist=12`), `0.00 mm` mirror symmetry, named `region` face
     attributes, and warped `trino_joints`. The output drops straight into `rig_tools.humanoid`
     and `face_tools` with zero manual re-looping or weight painting.
  2. **Tighter shape fidelity and cleaner bends:** Wrap beats QuadriFlow on two-way mean and
     95th-percentile surface distance across all three shapes (`1.17 mm` head, `0.93 mm` hand,
     `1.73 mm` body), passes `model inspect --topology --strict --profile bends` with zero
     findings on all three shapes, and doubles usable joint range before triangle inversion in
     `cargo xtask model bend` (elbows `90°` vs. `60°`, knees `70°` vs. `35°`, shoulders
     `67.5°` vs. `0°–34°`, neck `0` vs. `16` flipped tris).
  3. **Zero external dependencies:** Pure `bpy`/`bmesh`/`mathutils` + `numpy`, deterministic,
     and runs in `0.8–3.8 s` on parts (`~20 s` on an 81k-tri full body).
- **Where Wrap does NOT fit:**
  - Non-humanoid creatures or arbitrary silhouettes (a dragon, quadruped, or rocky prop) where no
    matching base topology exists. For static props that do not bend, QuadriFlow (after
    `mesh_tools.clean`) is acceptable; for bending creatures, build a planned quad base first.
  - Targets whose fingers are fused into one solid voxel blob without separation: separate the
    fingers on the target first, or wrap `tier="low"` (mitten) hands.
- **Next step after wrapping:** Bake high-frequency detail from the dense mesh onto the wrapped
  low-poly mesh with `paint_tools` / normal-map baking once UVs are laid out.

## Reproducing this trial

```bash
# Run the trial and re-render all 4 edge-loop pictures (via the capped runner):
blender -b --factory-startup --python-exit-code 1 -P tools/blender/retopo_trial.py -- target/retopo_trial

# Verify #392 and #393 on the exported GLBs:
cargo xtask model inspect target/retopo_trial/head_wrap.glb --topology --strict --profile bends
cargo xtask model bend target/retopo_trial/body_wrap_rigged.glb --range
```
