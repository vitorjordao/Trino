# Changelog

What a game has to change when it moves to a newer engine, and what it gains. Newest first. The
decisions behind each entry are in [docs/adr](docs/adr/).

## Unreleased

### Has to change

- **Mirrored models: triangles inside out, winding, negative scale** (PC and Web,
  [ADR 0081](docs/adr/0081-any-scale-and-mirror.md)). A draw whose matrix has a negative
  determinant (a scale negative on one axis, or on all three) is now rewound by the engine where
  `Caps::any_scale` is true: the PC's native profile and the Web. A game that reversed the
  triangles itself is wound twice there, and shows its inside. On the N64, the 3DS and the PC's
  console profiles nothing changed: there the game **still** has to do it.

  Look in the game's code for:
  - two indices swapped (`swap(1, 2)`, `[a, c, b]`) when a determinant or a scale is negative;
  - a second, reversed copy of a mesh picked for the mirrored side;
  - `double_sided: true` set only to hide the fault.

  One condition keeps one code for every target:

  ```rust
  // `m` mirrors, and this target draws it as it is wound.
  let by_hand = m.mirrors() && !r.caps().any_scale;
  let model = if by_hand { DOOR_REVERSED } else { DOOR };
  r.draw_model_matrix(model, &m, Material::VertexLit, &params);
  ```

  Vertices the game mirrors itself and draws with a plain matrix are not affected: keep reversing
  those everywhere.
- **`trino_render_wgpu`'s `MAX_DYNAMIC_DRAWS` is gone.** The limit is a setting now:
  `Renderer::set_dynamic_mesh_limit`, 256 unless asked
  (`trino_core::dynamic_mesh::DEFAULT_MESHES_PER_FRAME`).

### New

- Draws under a matrix that stretches unevenly or shears are lit as the mesh baked that way, on the
  PC and the Web ([ADR 0081](docs/adr/0081-any-scale-and-mirror.md)).
- `DrawFlags::BLEND`, `ModelParams::with_order`, `Renderer::set_dynamic_mesh_limit` and
  `dropped_meshes` ([ADR 0082](docs/adr/0082-blend-and-order.md)). An order holds inside one batch;
  the ADR lists what ends one.
- Poses given as joint matrices, `Renderer::push_joint_pose`
  ([ADR 0078](docs/adr/0078-joint-poses.md)).
- Shadows of the lamps a game marks, `Renderer::set_light_shadows`, on the PC and the Web under
  `set_linear_light` ([ADR 0084](docs/adr/0084-shadows-of-marked-lamps.md)).
- `PrecompileRequest::with_linear(LinearPasses)`: the linear light's pipelines, and the marked
  lamps', built at the load instead of in the first frame that needs them. Ask for it where the game
  loads if it marks a lamp in mid-play. A `PrecompileRequest` written field by field needs
  `linear: None`.
