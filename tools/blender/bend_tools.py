# What a pose does to the quads of a mesh, before the export makes triangles of them
# (issue #393). The baked model's own test is `cargo xtask model bend`.
#
#   exec(open("tools/blender/bend_tools.py").read())
#   bend_quads("Body", "Rig", {"leftLowerArm": ("X", 120)})
#
# The two measures are QuadLoom's (arXiv 2612.09587, table 5): how far the corner angles
# change, and the share of quads left with a corner under 30 or over 150 degrees.
import math

import bpy
from mathutils import Matrix, Quaternion

BAD_CORNER = (30.0, 150.0)


def _bend_corners(obj):
    """Corner angles in degrees of every quad of the evaluated mesh, by face index. A corner
    that a fold turned inside out reads over 180."""
    deps = bpy.context.evaluated_depsgraph_get()
    ev = obj.evaluated_get(deps)
    me = ev.to_mesh()
    try:
        co = [ev.matrix_world @ v.co for v in me.vertices]
        out = {}
        for p in me.polygons:
            if len(p.vertices) != 4:
                continue
            v = [co[i] for i in p.vertices]
            n = (v[2] - v[0]).cross(v[3] - v[1])
            angles = []
            for k in range(4):
                a, b = v[(k + 1) % 4] - v[k], v[k - 1] - v[k]
                if a.length < 1e-9 or b.length < 1e-9:
                    angles.append(0.0)
                    continue
                d = math.degrees(a.angle(b))
                angles.append(360.0 - d if a.cross(b).dot(n) < 0.0 else d)
            out[p.index] = angles
        return out
    finally:
        ev.to_mesh_clear()


def _bend_turn(turn):
    """`("X", degrees)` in the bone's own axes, or any rotation mathutils has."""
    if isinstance(turn, (tuple, list)) and len(turn) == 2 and isinstance(turn[0], str):
        return Matrix.Rotation(math.radians(turn[1]), 4, turn[0]).to_quaternion()
    if isinstance(turn, Quaternion):
        return turn.copy()
    return turn.to_quaternion()


def bend_quads(obj, arm, pose, worst=10):
    """Measure `obj` posed by the armature `arm` against its rest pose. `pose` turns bones from
    rest: {bone: ("X", degrees) | Quaternion | Euler}. The armature's pose is put back.

    Returns `angle_change_deg` (mean over every corner), `max_angle_change_deg`, `bad_share` and
    `bad_share_rest` (0..1), `quads`, and `worst`: (face index of the evaluated mesh, change)."""
    obj = bpy.data.objects[obj] if isinstance(obj, str) else obj
    arm = bpy.data.objects[arm] if isinstance(arm, str) else arm
    missing = [b for b in pose if b not in arm.pose.bones]
    if missing:
        raise ValueError(f"{arm.name} has no bone {', '.join(missing)}")
    if not any(m.type == 'ARMATURE' and m.object == arm for m in obj.modifiers) and obj.parent != arm:
        raise ValueError(f"{obj.name} does not follow {arm.name}")

    # A clip would pose the bones again on every evaluation: it is off meanwhile.
    data = arm.animation_data
    action = data.action if data else None
    slot = getattr(data, "action_slot", None) if data else None
    nla = data.use_nla if data else False
    was = {b.name: b.matrix_basis.copy() for b in arm.pose.bones}
    modes = {b.name: b.rotation_mode for b in arm.pose.bones}
    position = arm.data.pose_position
    try:
        if data:
            data.action, data.use_nla = None, False
        arm.data.pose_position = 'POSE'
        for b in arm.pose.bones:
            b.matrix_basis = Matrix.Identity(4)
        bpy.context.view_layer.update()
        rest = _bend_corners(obj)
        for name, turn in pose.items():
            arm.pose.bones[name].matrix_basis = _bend_turn(turn).to_matrix().to_4x4()
        bpy.context.view_layer.update()
        bent = _bend_corners(obj)
    finally:
        if data:
            data.action, data.use_nla = action, nla
            if slot is not None:
                data.action_slot = slot
        for b in arm.pose.bones:
            b.rotation_mode = modes[b.name]
            b.matrix_basis = was[b.name]
        arm.data.pose_position = position
        bpy.context.view_layer.update()
    if not rest:
        raise ValueError(f"{obj.name} has no quads")

    lo, hi = BAD_CORNER
    share = lambda q: sum(any(a < lo or a > hi for a in c) for c in q.values()) / len(q)
    change = {f: [abs(x - y) for x, y in zip(rest[f], bent[f])] for f in rest}
    order = sorted(change, key=lambda f: (-round(max(change[f]), 2), f))[:worst]
    return {
        "quads": len(rest),
        "angle_change_deg": round(sum(map(sum, change.values())) / (4 * len(rest)), 3),
        "max_angle_change_deg": round(max(map(max, change.values())), 3),
        "bad_share": round(share(bent), 4),
        "bad_share_rest": round(share(rest), 4),
        "worst": [(f, round(max(change[f]), 1)) for f in order],
    }
