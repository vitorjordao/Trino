"""Blender Python script to author the two tiny FBX models for tools/unity/fixture:
  1. Assets/Models/AsymmetricF.fbx: asymmetric one-sided letter F with two submeshes/materials,
     UVs, and a generic clip ("SpinF").
  2. Assets/Models/HumanoidHero.fbx: Humanoid skeleton (> 32 bones: 37 bones + WeaponSocket empty),
     skinned mesh with 4 weights per vertex, and a Humanoid walk clip with root motion.

Run with:
  ~/.local/bin/blender -b --python tools/unity/fixture/authoring/generate_fbx.py

  3. Assets/Models/ClusterModel.fbx (added for export version 2): an object with three child
     objects, for the model prefab that removes one of them (`removed_objects` of a model
     instance, spec section 6.2). Run only this one, so the two files above stay as they are:
  ~/.local/bin/blender -b --python tools/unity/fixture/authoring/generate_fbx.py -- cluster
"""

import math
import os
import bpy
import bmesh
from mathutils import Vector, Euler

FIXTURE = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
MODELS_DIR = os.path.join(FIXTURE, "Assets", "Models")
os.makedirs(MODELS_DIR, exist_ok=True)


def clear_scene():
    bpy.ops.wm.read_factory_settings(use_empty=True)


def build_asymmetric_f():
    clear_scene()
    scene = bpy.context.scene
    scene.render.fps = 30

    mesh = bpy.data.meshes.new("AsymmetricF_Mesh")
    obj = bpy.data.objects.new("AsymmetricF", mesh)
    scene.collection.objects.link(obj)

    mat_a = bpy.data.materials.new("F_StemMat")
    mat_a.diffuse_color = (0.85, 0.25, 0.2, 1.0)
    mat_b = bpy.data.materials.new("F_BarMat")
    mat_b.diffuse_color = (0.2, 0.55, 0.85, 1.0)
    mesh.materials.append(mat_a)
    mesh.materials.append(mat_b)

    # One-sided asymmetric letter F lying in XY (normal facing -Y in Blender -> +Z/-Z in Unity)
    # Stem (material 0): x in [0, 0.25], z in [0, 1.0]
    # Top bar (material 1): x in [0.25, 0.85], z in [0.75, 1.0]
    # Mid bar (material 1): x in [0.25, 0.65], z in [0.40, 0.60]
    bm = bmesh.new()
    uv_layer = bm.loops.layers.uv.new("UVMap")

    def add_quad(x0, z0, x1, z1, mat_idx):
        v0 = bm.verts.new((x0, 0.0, z0))
        v1 = bm.verts.new((x1, 0.0, z0))
        v2 = bm.verts.new((x1, 0.0, z1))
        v3 = bm.verts.new((x0, 0.0, z1))
        f = bm.faces.new((v0, v1, v2, v3))
        f.material_index = mat_idx
        uvs = [(x0, z0), (x1, z0), (x1, z1), (x0, z1)]
        for loop, uv in zip(f.loops, uvs):
            loop[uv_layer].uv = uv

    add_quad(0.0, 0.0, 0.25, 1.0, 0)
    add_quad(0.25, 0.75, 0.85, 1.0, 1)
    add_quad(0.25, 0.40, 0.65, 0.60, 1)

    bmesh.ops.triangulate(bm, faces=bm.faces[:])
    bm.to_mesh(mesh)
    bm.free()

    # Generic clip "SpinF": 15 frames (0.5 s at 30 fps) rotating 90 deg around Z (Y-up in Unity).
    action = bpy.data.actions.new("SpinF")
    obj.animation_data_create()
    obj.animation_data.action = action
    obj.rotation_mode = "XYZ"

    obj.rotation_euler = (0.0, 0.0, 0.0)
    obj.keyframe_insert(data_path="rotation_euler", frame=0)
    obj.rotation_euler = (0.0, 0.0, math.radians(90.0))
    obj.keyframe_insert(data_path="rotation_euler", frame=15)

    scene.frame_start = 0
    scene.frame_end = 15

    out_path = os.path.join(MODELS_DIR, "AsymmetricF.fbx")
    bpy.ops.export_scene.fbx(
        filepath=out_path,
        use_selection=False,
        apply_scale_options="FBX_SCALE_ALL",
        bake_anim=True,
        bake_anim_use_all_bones=False,
        bake_anim_use_nla_strips=False,
        bake_anim_use_all_actions=True,
        bake_anim_simplify_factor=0.0,
        add_leaf_bones=False,
    )
    print(f"Exported {out_path}")


def build_humanoid_hero():
    clear_scene()
    scene = bpy.context.scene
    scene.render.fps = 30

    # Create Humanoid armature with 37 bones (> 32 bones, valid T-pose facing -Y in Blender -> +Z in Unity)
    arm_data = bpy.data.armatures.new("HeroArmature")
    arm_obj = bpy.data.objects.new("HeroArmature", arm_data)
    scene.collection.objects.link(arm_obj)
    bpy.context.view_layer.objects.active = arm_obj
    bpy.ops.object.mode_set(mode="EDIT")

    # (name, parent_name, head(x,y,z), tail(x,y,z)) in Blender Z-up, -Y forward
    bones_spec = [
        ("Hips", None, (0.0, 0.0, 0.95), (0.0, 0.0, 1.05)),
        ("Spine", "Hips", (0.0, 0.0, 1.05), (0.0, 0.0, 1.22)),
        ("Chest", "Spine", (0.0, 0.0, 1.22), (0.0, 0.0, 1.38)),
        ("UpperChest", "Chest", (0.0, 0.0, 1.38), (0.0, 0.0, 1.50)),
        ("Neck", "UpperChest", (0.0, 0.0, 1.50), (0.0, 0.0, 1.60)),
        ("Head", "Neck", (0.0, 0.0, 1.60), (0.0, 0.0, 1.80)),
        ("Jaw", "Head", (0.0, -0.05, 1.63), (0.0, -0.10, 1.61)),
        ("Hair1", "Head", (0.0, 0.08, 1.75), (0.0, 0.16, 1.70)),
        ("Hair2", "Hair1", (0.0, 0.16, 1.70), (0.0, 0.22, 1.60)),
        # Left arm (+X in Blender when facing -Y -> Left side? Note: facing -Y, +X is character's LEFT!)
        ("LeftShoulder", "UpperChest", (0.05, 0.0, 1.46), (0.16, 0.0, 1.46)),
        ("LeftUpperArm", "LeftShoulder", (0.16, 0.0, 1.46), (0.44, 0.0, 1.46)),
        ("LeftLowerArm", "LeftUpperArm", (0.44, 0.0, 1.46), (0.70, 0.0, 1.46)),
        ("LeftHand", "LeftLowerArm", (0.70, 0.0, 1.46), (0.80, 0.0, 1.46)),
        ("LeftThumbProximal", "LeftHand", (0.74, -0.03, 1.45), (0.78, -0.05, 1.45)),
        ("LeftThumbDistal", "LeftThumbProximal", (0.78, -0.05, 1.45), (0.82, -0.06, 1.45)),
        ("LeftIndexProximal", "LeftHand", (0.80, -0.02, 1.46), (0.85, -0.02, 1.46)),
        ("LeftIndexDistal", "LeftIndexProximal", (0.85, -0.02, 1.46), (0.89, -0.02, 1.46)),
        ("LeftMiddleProximal", "LeftHand", (0.80, 0.0, 1.46), (0.86, 0.0, 1.46)),
        ("LeftMiddleDistal", "LeftMiddleProximal", (0.86, 0.0, 1.46), (0.90, 0.0, 1.46)),
        # Right arm (-X in Blender)
        ("RightShoulder", "UpperChest", (-0.05, 0.0, 1.46), (-0.16, 0.0, 1.46)),
        ("RightUpperArm", "RightShoulder", (-0.16, 0.0, 1.46), (-0.44, 0.0, 1.46)),
        ("RightLowerArm", "RightUpperArm", (-0.44, 0.0, 1.46), (-0.70, 0.0, 1.46)),
        ("RightHand", "RightLowerArm", (-0.70, 0.0, 1.46), (-0.80, 0.0, 1.46)),
        ("RightThumbProximal", "RightHand", (-0.74, -0.03, 1.45), (-0.78, -0.05, 1.45)),
        ("RightThumbDistal", "RightThumbProximal", (-0.78, -0.05, 1.45), (-0.82, -0.06, 1.45)),
        ("RightIndexProximal", "RightHand", (-0.80, -0.02, 1.46), (-0.85, -0.02, 1.46)),
        ("RightIndexDistal", "RightIndexProximal", (-0.85, -0.02, 1.46), (-0.89, -0.02, 1.46)),
        ("RightMiddleProximal", "RightHand", (-0.80, 0.0, 1.46), (-0.86, 0.0, 1.46)),
        ("RightMiddleDistal", "RightMiddleProximal", (-0.86, 0.0, 1.46), (-0.90, 0.0, 1.46)),
        # Left leg (+X)
        ("LeftUpperLeg", "Hips", (0.10, 0.0, 0.92), (0.10, 0.0, 0.50)),
        ("LeftLowerLeg", "LeftUpperLeg", (0.10, 0.0, 0.50), (0.10, 0.0, 0.08)),
        ("LeftFoot", "LeftLowerLeg", (0.10, 0.0, 0.08), (0.10, -0.10, 0.02)),
        ("LeftToes", "LeftFoot", (0.10, -0.10, 0.02), (0.10, -0.18, 0.02)),
        # Right leg (-X)
        ("RightUpperLeg", "Hips", (-0.10, 0.0, 0.92), (-0.10, 0.0, 0.50)),
        ("RightLowerLeg", "RightUpperLeg", (-0.10, 0.0, 0.50), (-0.10, 0.0, 0.08)),
        ("RightFoot", "RightLowerLeg", (-0.10, 0.0, 0.08), (-0.10, -0.10, 0.02)),
        ("RightToes", "RightFoot", (-0.10, -0.10, 0.02), (-0.10, -0.18, 0.02)),
    ]
    assert len(bones_spec) == 37

    ebones = {}
    for name, parent, head, tail in bones_spec:
        eb = arm_data.edit_bones.new(name)
        eb.head = Vector(head)
        eb.tail = Vector(tail)
        if parent is not None:
            eb.parent = ebones[parent]
        ebones[name] = eb

    bpy.ops.object.mode_set(mode="OBJECT")

    # Add a non-bone marker (socket) parented to RightHand bone (#180 markers test)
    socket = bpy.data.objects.new("WeaponSocket", None)
    socket.empty_display_type = "PLAIN_AXES"
    scene.collection.objects.link(socket)
    socket.parent = arm_obj
    socket.parent_type = "BONE"
    socket.parent_bone = "RightHand"
    socket.location = (0.0, 0.05, 0.0)

    # Create a low-poly skinned body mesh with 4 weights per vertex
    mesh = bpy.data.meshes.new("HeroBody_Mesh")
    body = bpy.data.objects.new("HeroBody", mesh)
    scene.collection.objects.link(body)

    mat = bpy.data.materials.new("HeroMat")
    mat.diffuse_color = (0.45, 0.25, 0.75, 1.0)
    mesh.materials.append(mat)

    bm = bmesh.new()
    # Simple stacked box column covering hips -> spine -> chest -> head + arms/legs
    bmesh.ops.create_cube(bm, size=1.0)
    bmesh.ops.subdivide_edges(bm, edges=bm.edges[:], cuts=3, use_grid_fill=True)
    for v in bm.verts:
        v.co.x *= 0.45
        v.co.y *= 0.25
        v.co.z = (v.co.z + 0.5) * 1.75
    bmesh.ops.triangulate(bm, faces=bm.faces[:])
    bm.to_mesh(mesh)
    bm.free()

    # Bind mesh to armature
    body.parent = arm_obj
    mod = body.modifiers.new("Armature", "ARMATURE")
    mod.object = arm_obj

    # Create vertex groups for all 37 bones so every bindpose is exported, and assign 4 weights/vert
    vgroups = {name: body.vertex_groups.new(name=name) for name, _, _, _ in bones_spec}
    bone_centers = {
        name: (Vector(head) + Vector(tail)) * 0.5 for name, _, head, tail in bones_spec
    }

    for vi, v in enumerate(mesh.vertices):
        # Find 4 nearest bones and assign normalized inverse-distance weights
        dists = []
        for name, center in bone_centers.items():
            d = (v.co - center).length + 0.05
            dists.append((d, name))
        dists.sort(key=lambda x: x[0])
        top4 = dists[:4]
        inv = [1.0 / d for d, _ in top4]
        total = sum(inv)
        for w_raw, (_, bname) in zip(inv, top4):
            vgroups[bname].add([vi], w_raw / total, "REPLACE")

    # Author a 15-frame (0.5 s at 30 fps) walk cycle with root motion on Hips + leg/arm swing
    bpy.context.view_layer.objects.active = arm_obj
    bpy.ops.object.mode_set(mode="POSE")
    action = bpy.data.actions.new("HeroWalkClip")
    arm_obj.animation_data_create()
    arm_obj.animation_data.action = action

    pb = arm_obj.pose.bones
    for name in ("Hips", "LeftUpperLeg", "RightUpperLeg", "LeftUpperArm", "RightUpperArm", "Spine"):
        pb[name].rotation_mode = "XYZ"

    # Keyframes at frames 0, 7, 15. The hips' travel is given in armature space (forward is -Y,
    # up is +Z: 0.9 m forward with a 3 cm bob) and turned into the bone's own axes, which is
    # what a pose location is measured in.
    keyframes = [
        (0, (0.0, 0.0, 0.0), 0.35, -0.35, -0.25, 0.25, 0.0),
        (7, (0.0, -0.45, 0.03), -0.35, 0.35, 0.25, -0.25, 0.12),
        (15, (0.0, -0.90, 0.0), 0.35, -0.35, -0.25, 0.25, 0.0),
    ]
    hips_rest_inv = pb["Hips"].bone.matrix_local.to_3x3().inverted()
    for frame, hips_travel, l_leg, r_leg, l_arm, r_arm, spine_twist in keyframes:
        pb["Hips"].location = hips_rest_inv @ Vector(hips_travel)
        pb["Hips"].keyframe_insert(data_path="location", frame=frame)
        pb["LeftUpperLeg"].rotation_euler = (l_leg, 0.0, 0.0)
        pb["LeftUpperLeg"].keyframe_insert(data_path="rotation_euler", frame=frame)
        pb["RightUpperLeg"].rotation_euler = (r_leg, 0.0, 0.0)
        pb["RightUpperLeg"].keyframe_insert(data_path="rotation_euler", frame=frame)
        pb["LeftUpperArm"].rotation_euler = (l_arm, 0.0, 0.0)
        pb["LeftUpperArm"].keyframe_insert(data_path="rotation_euler", frame=frame)
        pb["RightUpperArm"].rotation_euler = (r_arm, 0.0, 0.0)
        pb["RightUpperArm"].keyframe_insert(data_path="rotation_euler", frame=frame)
        pb["Spine"].rotation_euler = (0.0, spine_twist, 0.0)
        pb["Spine"].keyframe_insert(data_path="rotation_euler", frame=frame)

    bpy.ops.object.mode_set(mode="OBJECT")
    scene.frame_start = 0
    scene.frame_end = 15

    out_path = os.path.join(MODELS_DIR, "HumanoidHero.fbx")
    bpy.ops.export_scene.fbx(
        filepath=out_path,
        use_selection=False,
        apply_scale_options="FBX_SCALE_ALL",
        bake_anim=True,
        bake_anim_use_all_bones=True,
        bake_anim_use_nla_strips=False,
        bake_anim_use_all_actions=True,
        bake_anim_simplify_factor=0.0,
        add_leaf_bones=False,
    )
    print(f"Exported {out_path}")


def build_cluster():
    clear_scene()
    scene = bpy.context.scene
    scene.render.fps = 30

    root = bpy.data.objects.new("ClusterModel", None)
    scene.collection.objects.link(root)

    def add_part(name, offset, size):
        mesh = bpy.data.meshes.new(name + "_Mesh")
        bm = bmesh.new()
        bmesh.ops.create_cube(bm, size=size)
        bm.to_mesh(mesh)
        bm.free()
        obj = bpy.data.objects.new(name, mesh)
        scene.collection.objects.link(obj)
        obj.parent = root
        obj.location = offset
        return obj

    add_part("PartA", (0.0, 0.0, 0.0), 0.5)
    add_part("PartB", (1.0, 0.0, 0.0), 0.4)
    add_part("PartC", (-1.0, 0.0, 0.0), 0.3)

    out_path = os.path.join(MODELS_DIR, "ClusterModel.fbx")
    bpy.ops.export_scene.fbx(
        filepath=out_path,
        use_selection=False,
        apply_scale_options="FBX_SCALE_ALL",
        bake_anim=False,
        add_leaf_bones=False,
    )
    print(f"Exported {out_path}")


if __name__ == "__main__":
    import sys

    wanted = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else ["f", "hero"]
    if "f" in wanted:
        build_asymmetric_f()
    if "hero" in wanted:
        build_humanoid_hero()
    if "cluster" in wanted:
        build_cluster()
