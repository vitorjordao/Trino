# Blender 5: what changed under scripts

Checked with Blender 5.2, headless (`blender -b --factory-startup -P script.py -- args`).
Add a line when one more bites.

| Old habit | Now |
|---|---|
| `bpy.ops.export_scene.gltf(...)` by hand | `export_glb` of `trino_export.py`: axes, custom attributes, animations as Trino bakes them |
| `mesh.use_auto_smooth`, `calc_normals()` | Gone. `polygon.use_smooth`; normals are always there; sharp edges are the `sharp_edge` attribute |
| `mesh.vertex_colors` | `mesh.color_attributes.new(name, 'FLOAT_COLOR', 'POINT')` |
| `scene.render.engine = "BLENDER_EEVEE_NEXT"` | The identifier changed twice: assign inside `try`, the `TypeError` lists the valid ones. `BLENDER_WORKBENCH` always works and needs no light |
| `action.fcurves` | Actions have layers, slots and channelbags. Insert keys with `obj.keyframe_insert` |
| `bpy.ops.*` in background | Needs the right context and fails quietly. Use `bpy.data`, `bmesh` and the modifiers' API |
| Reading `obj.matrix_world` right after moving it | Stale until `bpy.context.view_layer.update()` |
| `bpy.context.view_layer.objects.active` of a new object | It must be linked to a collection first |
| A script's error in `-b` mode | Blender exits with 0. Pass `--python-exit-code 1` |
| View transform `AgX` (default) | Washes colors out of a check picture: `scene.view_settings.view_transform = "Standard"` |
| `bmesh` after changing topology | `ensure_lookup_table()` before `bm.verts[i]` |

- Shader nodes: look them up by `node.type`, never by name (names are translated).
- One process per picture set: `bpy.ops.wm.read_factory_settings(use_empty=True)` first.
- Order matters for repeatable bytes: never iterate a `set` of vertices to create geometry.
