# ADR 0081: draws under any scale and any mirror

Status: accepted (December 2026). Issue #222, items 2 and 3. No format change: one field in `Caps`
and six functions on `Mat34` and `Mesh`. (0074 to 0080 belong to other open work.)

## Context

`draw_model_matrix` takes any affine matrix, and two things came out wrong under some of them:

- **Normals.** The T&L turned a normal with the matrix itself. That is right for a rotation and an
  equal scale. A ball scaled (1, 3, 1) was lit as if its sides leaned the other way.
- **Winding.** A matrix with a negative determinant (one axis negative, or three) reverses every
  triangle. The pipelines cull by a fixed winding, so the model showed its inside.

## Decisions

### 1. The normal goes along the inverse transpose, and only where it matters

`Mat34::transform_normal` computes it from the cofactors: `cof(M) = det(M) · M⁻ᵀ`, so no division,
and an answer for a matrix that flattens. Its sign is the determinant's, or a mirrored normal would
point inward. Its length is the one `M · n` has: where several joints weigh on one vertex the
normals are summed before they are normalized, and another length would move the sum for every skin.

The renderer takes that path only for a draw that needs it (`Mesh::skewed_by`):

| Draw | Test |
|---|---|
| no skeleton | the matrix's axes have different lengths or lean on each other, **and** the mesh has a normal off its axes. A box stretched along its own axes was right before and keeps its bytes |
| skeleton | any joint's matrix is so, or the draw's is |

"Different" is past 2 % of the largest squared length (1 % of scale, or a degree of lean). The core's
`sin` and `cos` leave up to 0.4 % in one rotation and more in a hierarchy's product, and a plain
rotation must keep its picture, byte for byte.

### 2. A mirrored draw is rewound, not culled the other way

A second front face would double every 3D pipeline (blend, lit, linear, HDR, MSAA, cutout, water).
The GPU path draws a mirrored copy through an index buffer that swaps the last two corners of each
triangle (0 2 1, 3 5 4, ..), one buffer for all meshes, made by the first mirrored draw. Copies of
one `draw_model_instances` call may be wound either way: the call splits where the winding changes,
and the batches merge again by state.

A skeleton has one winding for the draw: the majority of its joints' (a rig mirrored as a whole has
them all). A rig with one mirrored limb still shows that limb inside out: bake that limb mirrored.

### 3. The CPU path places the mesh first; the core's T&L is untouched

The PC's CPU T&L is the core's, and the N64 and the 3DS share it. Its static path sits 132 bytes
under the N64's 16 KB instruction cache. So the host moves such a mesh to the world (positions,
normals, rewound indices) and hands the core a still mesh and the identity. The two paths' pictures
are held together by the same reference.

### 4. The consoles keep what they had: `Caps::any_scale`

True on the PC's native profile and the Web. False on the N64, the 3DS and the PC's console
profiles, which draw what their console draws: a curved surface under an uneven scale is lit by the
matrix, a mirrored model shows its inside. On those, bake the mesh at its size, or its mirror as a
mesh of its own (`mirror_x`). Neither console runs or links any of this in a draw, so there is
nothing to measure in one; the rule would have to go in the T&L (the I-cache above) and in four RSP
overlays, whose instruction memory is full.

### 5. Shadows

The shadow map doesn't cull, so a mirrored caster was already right. The planar tier flattens the
triangles that face the light: on the native profile it takes them rewound.

## Consequences

- A game that rewound its triangles by hand for a mirrored matrix, or passed a second mesh, must
  stop: it would now be wound twice. One that passes the mirrored geometry with a plain matrix is
  not affected.
COST

## Rejected

- **The inverse transpose for every draw.** 3 cross products per vertex for all, and rounding that
  moves every golden.
- **Dropping the cull for mirrored draws.** Twice the fragments, and translucent models show both
  sides.
