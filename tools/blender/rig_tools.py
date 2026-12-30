# Rigging + animation helpers for Trino's **rigid skeleton** model.
#
# What Trino bakes (crates/asset-pipeline/src/model.rs):
# - Each vertex follows exactly ONE joint. With a skin, the heaviest weight wins
#   (blended weights are snapped — joints crack instead of bending). Without a skin,
#   every scene node becomes a joint and its mesh follows it.
# - At most 32 joints per model; one skin per file.
# - Animations: node translation / rotation / scale. No morph targets (shape keys).
#   CUBICSPLINE tangents are dropped (LINEAR is what you want anyway).
# - Clips are sampled at the manifest's `anim_fps` (default 15) and loop unless
#   listed in `once = [...]`.
#
# Two ways to build an animated object, both supported:
#   A. RIGID PARTS (simplest, N64-authentic): one mesh object per moving part, parented
#      in a hierarchy, origin at the part's pivot (shoulder, hinge, axle). Animate the
#      OBJECTS. A static prop with one moving part is just two objects.
#   B. ARMATURE: one mesh skinned to bones with weight 1.0 per vertex (use snap_rigid
#      to preview exactly what Trino will do). Handy when you already have a rig.
#
# Load: exec(open(r"<repo>/tools/blender/rig_tools.py", encoding="utf-8").read(), bpy.app.driver_namespace)
#
#   ns["part_report"]("Robot")                  # hierarchy, pivots, joint count vs 32
#   ns["set_pivot"]("arm_l", (0.45, 0, 1.35))   # move an object's origin without moving its mesh
#   ns["key_rot"]("arm_l", frame, [("X", 30)])  # rotation key in the PARENT's frame
#   ns["make_clip"]("walk", objs, length, keys) # one action per clip, ready for export
#   ns["rigid_check"]("Body")                   # vertices whose top weight < 0.99 (will crack)
#   ns["snap_rigid"]("Body")                    # set every vertex to its heaviest group = Trino's result
#
# A person on the standard skeleton (issue #395, ADR 0116) is the second half of this file:
#   humanoid, weights_by_rule, weights_report, parts_rig; clips in humanoid_clips.py.
#
# STATUS: validated on Blender 4.5 LTS and 5.2 LTS by `cargo xtask blender smoke` (written for
# 4.2+/5.x, actions with slots handled). Verify with `cargo xtask model inspect`.
import bpy, json, math
from mathutils import Matrix, Vector

AX = {"X": Vector((1, 0, 0)), "Y": Vector((0, 1, 0)), "Z": Vector((0, 0, 1))}
MAX_JOINTS = 32


def rot_matrix(rots):
    """[(axis, degrees), ...] applied in order (axis = 'X'/'Y'/'Z' or a vector)."""
    R = Matrix.Identity(3)
    for ax, deg in rots:
        R = Matrix.Rotation(math.radians(deg), 3, AX[ax] if isinstance(ax, str) else Vector(ax)) @ R
    return R


def part_report(root_name):
    """Hierarchy under root: joints Trino will create for an animated rigid-part
    model (every node), plus pivots and triangle counts."""
    root = bpy.data.objects[root_name]
    rows = []

    def walk(o, depth):
        tris = 0
        if o.type == 'MESH':
            tris = sum(len(p.vertices) - 2 for p in o.data.polygons)
        rows.append({"name": o.name, "depth": depth, "type": o.type, "tris": tris,
                     "pivot": tuple(round(v, 3) for v in o.matrix_world.translation)})
        for c in o.children:
            walk(c, depth + 1)

    walk(root, 0)
    n = len(rows)
    return {
        "nodes": rows,
        "joints_if_animated": n,
        "ok": n <= MAX_JOINTS,
        "hint": None if n <= MAX_JOINTS else "join static parts into their parent (Ctrl+J) — Trino allows 32 joints",
    }


def set_pivot(obj_name, world_point):
    """Move an object's origin to world_point keeping the mesh where it is
    (the joint pivot for a rigid part)."""
    o = bpy.data.objects[obj_name]
    p = Vector(world_point)
    local = o.matrix_world.inverted() @ p
    o.data.transform(Matrix.Translation(-local))
    o.matrix_world = o.matrix_world @ Matrix.Translation(local)
    return tuple(o.matrix_world.translation)


def _set_action(obj, action):
    obj.animation_data_create()
    obj.animation_data.action = action
    if action is not None and getattr(action, "slots", None):
        try:
            obj.animation_data.action_slot = action.slots[0]
        except Exception:
            pass


def key_rot(obj_name, frame, rots, rest=None):
    """Keyframe a rotation (quaternion) relative to the object's rest rotation,
    expressed in the parent's frame — 'rotate arm_l 30° around X'."""
    o = bpy.data.objects[obj_name]
    base = rest if rest is not None else o.get("_rest_q")
    if base is None:
        o["_rest_q"] = list(o.matrix_basis.to_quaternion())
        base = o["_rest_q"]
    from mathutils import Quaternion
    q = rot_matrix(rots).to_quaternion() @ Quaternion(base)
    o.rotation_mode = 'QUATERNION'
    o.rotation_quaternion = q
    o.keyframe_insert("rotation_quaternion", frame=frame)


def key_loc(obj_name, frame, offset):
    o = bpy.data.objects[obj_name]
    base = o.get("_rest_t")
    if base is None:
        o["_rest_t"] = list(o.location)
        base = o["_rest_t"]
    o.location = Vector(base) + Vector(offset)
    o.keyframe_insert("location", frame=frame)


def make_clip(name, objects, length, keys, loop=True):
    """Create one action per object named '<name>' and key it.
    keys: list of (frame, {obj_name: [(axis, deg), ...]}). For loops the last key
    repeats frame 0 so the seam is invisible. Returns the actions.

    glTF export groups actions into animations by NLA track/strip name; see
    trino_export.stash_clips — run it after creating every clip."""
    actions = []
    for name_obj in objects:
        o = bpy.data.objects[name_obj]
        act = bpy.data.actions.get(f"{name}__{name_obj}") or bpy.data.actions.new(f"{name}__{name_obj}")
        act.use_fake_user = True
        _set_action(o, act)
        actions.append(act)
    for frame, pose in keys:
        for obj_name, rots in pose.items():
            key_rot(obj_name, frame, rots)
    if loop and keys:
        f0, p0 = keys[0]
        for obj_name, rots in p0.items():
            key_rot(obj_name, f0 + length, rots)
    for act in actions:
        for fc in _fcurves(act):
            for kp in fc.keyframe_points:
                kp.interpolation = 'LINEAR'
    bpy.context.scene.frame_end = max(bpy.context.scene.frame_end, int(length))
    return actions


def _fcurves(action):
    # Blender 5 layered actions keep fcurves in channelbags; older ones on the action.
    if hasattr(action, "fcurves"):
        return list(action.fcurves)
    out = []
    for layer in getattr(action, "layers", []):
        for strip in layer.strips:
            for bag in getattr(strip, "channelbags", []):
                out.extend(bag.fcurves)
    return out


def rigid_check(mesh_name, threshold=0.99):
    """Vertices whose strongest group weight is below threshold — Trino snaps
    them to that group, so blended joints crack. Fix in Blender (or snap_rigid)."""
    o = bpy.data.objects[mesh_name]
    bad = []
    for v in o.data.vertices:
        ws = sorted((g.weight for g in v.groups), reverse=True)
        top = ws[0] if ws else 0.0
        if top < threshold:
            bad.append(v.index)
    return {"vertices": len(o.data.vertices), "blended": len(bad), "sample": bad[:20]}


def snap_rigid(mesh_name):
    """Make every vertex weight 1.0 on its heaviest group (what the Trino bake does),
    so Blender previews the in-game deformation exactly."""
    o = bpy.data.objects[mesh_name]
    groups = o.vertex_groups
    for v in o.data.vertices:
        if not v.groups:
            continue
        best = max(v.groups, key=lambda g: g.weight).group
        for g in list(v.groups):
            groups[g.group].remove([v.index])
        groups[best].add([v.index], 1.0, 'REPLACE')
    o.data.update()
    return rigid_check(mesh_name)


def bake_to_deform(arm, ctrl_action, out_name, frame_end, frame_start=0):
    """Visual bake of a control action (IK, constraints) onto the deform bones —
    glTF exports plain bone transforms. Mute constraints afterwards so the IK does
    not keep driving the pose."""
    _set_action(arm, ctrl_action)
    sc = bpy.context.scene
    sc.frame_start, sc.frame_end = frame_start, frame_end
    for ob in bpy.context.selected_objects:
        ob.select_set(False)
    bpy.context.view_layer.objects.active = arm
    arm.select_set(True)
    bpy.ops.object.mode_set(mode='POSE')
    for pb in arm.pose.bones:
        sel = pb.bone.use_deform
        if hasattr(pb, "select"):
            pb.select = sel
        else:
            pb.bone.select = sel
    old = bpy.data.actions.get(out_name)
    if old:
        bpy.data.actions.remove(old)
    bpy.ops.nla.bake(frame_start=frame_start, frame_end=frame_end, step=1, only_selected=True,
                     visual_keying=True, clear_constraints=False, clear_parents=False,
                     use_current_action=False, clean_curves=False, bake_types={'POSE'},
                     channel_types={'LOCATION', 'ROTATION'})
    baked = arm.animation_data.action
    baked.name = out_name
    baked.use_fake_user = True
    bpy.ops.object.mode_set(mode='OBJECT')
    for pb in arm.pose.bones:
        for c in pb.constraints:
            c.mute = True
    return baked


# ---- Standard humanoid skeleton, rule-based weights, and rigid parts (#395) --
# Matches crates/asset-pipeline/src/humanoid.skeleton.ron (VRM 1.0 names, Blender Z-up, -Y fwd).

HUMANOID_TIERS = {
    "full": {"max_joints": 128, "max_weights": 4},
    "low": {"max_joints": 32, "max_weights": 2},
    "parts": {"max_joints": 32, "max_weights": 1},
}

HUMANOID_PARENTS = {
    "hips": None,
    "spine": "hips",
    "chest": "spine",
    "upperChest": "chest",
    "neck": "upperChest",
    "head": "neck",
    "jaw": "head",
    "leftEye": "head",
    "rightEye": "head",
    "leftShoulder": "upperChest",
    "leftUpperArm": "leftShoulder",
    "leftLowerArm": "leftUpperArm",
    "leftHand": "leftLowerArm",
    "rightShoulder": "upperChest",
    "rightUpperArm": "rightShoulder",
    "rightLowerArm": "rightUpperArm",
    "rightHand": "rightLowerArm",
    "leftUpperLeg": "hips",
    "leftLowerLeg": "leftUpperLeg",
    "leftFoot": "leftLowerLeg",
    "leftToes": "leftFoot",
    "rightUpperLeg": "hips",
    "rightLowerLeg": "rightUpperLeg",
    "rightFoot": "rightLowerLeg",
    "rightToes": "rightFoot",
}
for _side in ("left", "right"):
    HUMANOID_PARENTS[f"{_side}ThumbMetacarpal"] = f"{_side}Hand"
    HUMANOID_PARENTS[f"{_side}ThumbProximal"] = f"{_side}ThumbMetacarpal"
    HUMANOID_PARENTS[f"{_side}ThumbDistal"] = f"{_side}ThumbProximal"
    for _f in ("Index", "Middle", "Ring", "Little"):
        HUMANOID_PARENTS[f"{_side}{_f}Proximal"] = f"{_side}Hand"
        HUMANOID_PARENTS[f"{_side}{_f}Intermediate"] = f"{_side}{_f}Proximal"
        HUMANOID_PARENTS[f"{_side}{_f}Distal"] = f"{_side}{_f}Intermediate"

# Helper/twist bones (names shared with helper-joint work).
HUMANOID_HELPERS = (
    ("twist_upperarm_l", "leftUpperArm", "twist", 0.50),
    ("twist_upperarm_r", "rightUpperArm", "twist", 0.50),
    ("twist_forearm_l", "leftLowerArm", "twist", 0.50),
    ("twist_forearm_r", "rightLowerArm", "twist", 0.50),
    ("help_shoulder_l", "leftShoulder", "help", 1.00),
    ("help_shoulder_r", "rightShoulder", "help", 1.00),
    ("help_elbow_l", "leftUpperArm", "help", 1.00),
    ("help_elbow_r", "rightUpperArm", "help", 1.00),
    ("help_wrist_l", "leftLowerArm", "help", 1.00),
    ("help_wrist_r", "rightLowerArm", "help", 1.00),
    ("help_knee_l", "leftUpperLeg", "help", 1.00),
    ("help_knee_r", "rightUpperLeg", "help", 1.00),
)
for _hn, _hp, _, _ in HUMANOID_HELPERS:
    HUMANOID_PARENTS[_hn] = _hp

_LOW_SWALLOW = {
    "jaw": "head",
    "leftEye": "head",
    "rightEye": "head",
    "twist_forearm_l": "leftLowerArm",
    "twist_forearm_r": "rightLowerArm",
    "twist_upperarm_l": "leftUpperArm",
    "twist_upperarm_r": "rightUpperArm",
}
for _side in ("left", "right"):
    for _n in ("ThumbMetacarpal", "ThumbProximal", "ThumbDistal",
               "IndexProximal", "IndexIntermediate", "IndexDistal",
               "MiddleProximal", "MiddleIntermediate", "MiddleDistal",
               "RingProximal", "RingIntermediate", "RingDistal",
               "LittleProximal", "LittleIntermediate", "LittleDistal"):
        _LOW_SWALLOW[f"{_side}{_n}"] = f"{_side}Hand"

_PARTS_SWALLOW = dict(_LOW_SWALLOW)
_PARTS_SWALLOW.update({
    "upperChest": "chest",
    "neck": "chest",
    "leftShoulder": "chest",
    "rightShoulder": "chest",
    "leftToes": "leftFoot",
    "rightToes": "rightFoot",
})

SWALLOW_MAP = {
    "full": {},
    "low": _LOW_SWALLOW,
    "parts": _PARTS_SWALLOW,
}


def swallow_target(tier, joint, parents=None):
    """Return the kept joint that swallows `joint` on `tier`, or `joint` itself
    if it is kept on `tier`."""
    if tier not in SWALLOW_MAP:
        raise ValueError(f"unknown tier {tier!r} (expected full, low, or parts)")
    table = SWALLOW_MAP[tier]
    pmap = parents if parents is not None else HUMANOID_PARENTS
    cur = joint
    for _ in range(32):
        if cur in table:
            cur = table[cur]
            continue
        if tier != "full":
            if cur.startswith("face_") or cur.startswith("hair_"):
                cur = "head"
                continue
            if cur.startswith("twist_") or cur.startswith("help_") or cur.startswith("cloth_"):
                nxt = pmap.get(cur)
                if nxt:
                    cur = nxt
                    continue
        break
    return cur


def _z_hint(name):
    """Deterministic +Z alignment vector (Blender Z-up, -Y forward) matching
    crates/asset-pipeline/src/humanoid.skeleton.ron."""
    if name in ("leftUpperLeg", "leftLowerLeg", "rightUpperLeg", "rightLowerLeg",
                "help_knee_l", "help_knee_r"):
        return Vector((0.0, 1.0, 0.0))
    if name in ("leftFoot", "leftToes", "rightFoot", "rightToes",
                "jaw", "leftEye", "rightEye"):
        return Vector((0.0, 0.0, -1.0))
    if name == "leftHand" or (name.startswith("left") and any(
            k in name for k in ("Thumb", "Index", "Middle", "Ring", "Little"))):
        return Vector((-0.70710678, 0.0, -0.70710678))
    if name == "rightHand" or (name.startswith("right") and any(
            k in name for k in ("Thumb", "Index", "Middle", "Ring", "Little"))):
        return Vector((0.70710678, 0.0, -0.70710678))
    return Vector((0.0, -1.0, 0.0))


def _bone_side(name):
    """Return 'l', 'r', or None for a joint name."""
    if name.startswith("left") or name.endswith("_l"):
        return "l"
    if name.startswith("right") or name.endswith("_r"):
        return "r"
    return None


def _mirror_bone(name):
    if name.startswith("left"):
        return "right" + name[4:]
    if name.startswith("right"):
        return "left" + name[5:]
    if name.endswith("_l"):
        return name[:-2] + "_r"
    if name.endswith("_r"):
        return name[:-2] + "_l"
    return name


def _joints_from_input(source):
    """Extract {name: {head, tail, kind}} from a Blender object, its name, or a dict."""
    obj = None
    if isinstance(source, str):
        obj = bpy.data.objects[source]
    elif hasattr(source, "type"):
        obj = source
    if obj is not None:
        raw = obj.get("trino_joints")
        if raw is None:
            raise ValueError(f"object {obj.name!r} has no `trino_joints` property")
        return obj, json.loads(raw) if isinstance(raw, str) else dict(raw)
    if isinstance(source, dict):
        if "landmarks" in source:
            # Proportions table from body_tools: compute joints from landmarks.
            import os
            here = os.path.dirname(os.path.abspath(__file__)) if "__file__" in globals() else None
            ns = {}
            if here and os.path.exists(os.path.join(here, "body_tools.py")):
                exec(open(os.path.join(here, "body_tools.py"), encoding="utf-8").read(), ns)
                return None, ns["body_joints"](source)
        return None, dict(source)
    raise TypeError(f"unsupported humanoid() source: {type(source).__name__}")


def _ordered_bones(joints_map):
    """Parent-first deterministic ordering of joints."""
    preferred = [
        "hips", "spine", "chest", "upperChest", "neck", "head", "jaw", "leftEye", "rightEye",
        "leftShoulder", "leftUpperArm", "leftLowerArm", "leftHand",
        "rightShoulder", "rightUpperArm", "rightLowerArm", "rightHand",
        "leftUpperLeg", "leftLowerLeg", "leftFoot", "leftToes",
        "rightUpperLeg", "rightLowerLeg", "rightFoot", "rightToes",
    ]
    for side in ("left", "right"):
        for n in ("ThumbMetacarpal", "ThumbProximal", "ThumbDistal",
                  "IndexProximal", "IndexIntermediate", "IndexDistal",
                  "MiddleProximal", "MiddleIntermediate", "MiddleDistal",
                  "RingProximal", "RingIntermediate", "RingDistal",
                  "LittleProximal", "LittleIntermediate", "LittleDistal"):
            preferred.append(f"{side}{n}")
    preferred += [h[0] for h in HUMANOID_HELPERS]
    order = [n for n in preferred if n in joints_map]
    for n in sorted(joints_map):
        if n not in order:
            order.append(n)
    return order


def humanoid(obj, tier="full", helpers=False, name=None):
    """Build a standard VRM 1.0 humanoid armature from `obj['trino_joints']` (or
    a joints dict), aligned to `crates/asset-pipeline/src/humanoid.skeleton.ron`. If `obj` is a
    mesh object, bind it with `weights_by_rule` limited to the tier's budget.

    Tiers: 'full' (PC/Web <=128 joints, 4 weights), 'low' (3DS <=32, 2 weights),
    'parts' (N64 <=32, rigid 1 weight)."""
    if tier not in HUMANOID_TIERS:
        raise ValueError(f"unknown tier {tier!r} (expected full, low, or parts)")
    mesh_obj, raw_joints = _joints_from_input(obj)
    spec = HUMANOID_TIERS[tier]

    # Filter joints for this tier.
    kept = {}
    for jname, data in raw_joints.items():
        if swallow_target(tier, jname) == jname:
            kept[jname] = {
                "head": Vector(data["head"]),
                "tail": Vector(data["tail"]),
            }

    # Add helper/twist joints on full tier when requested.
    if helpers and tier == "full":
        for hname, hparent, hkind, along in HUMANOID_HELPERS:
            if hparent not in kept:
                continue
            p_head = kept[hparent]["head"]
            p_tail = kept[hparent]["tail"]
            seg = p_tail - p_head
            seg_len = seg.length
            if seg_len < 1e-5:
                continue
            if hkind == "twist":
                head = p_head + seg * along
                tail = p_tail.copy()
            else:
                head = p_head + seg * along
                # Short helper bone extending along child or parent axis.
                child_ref = {
                    "help_shoulder_l": "leftUpperArm", "help_shoulder_r": "rightUpperArm",
                    "help_elbow_l": "leftLowerArm", "help_elbow_r": "rightLowerArm",
                    "help_wrist_l": "leftHand", "help_wrist_r": "rightHand",
                    "help_knee_l": "leftLowerLeg", "help_knee_r": "rightLowerLeg",
                }.get(hname)
                if child_ref and child_ref in kept:
                    d = (kept[child_ref]["tail"] - kept[child_ref]["head"]).normalized()
                    tail = head + d * max(0.025, 0.25 * seg_len)
                else:
                    tail = head + seg.normalized() * max(0.025, 0.25 * seg_len)
            kept[hname] = {"head": head, "tail": tail}

    order = _ordered_bones(kept)
    if len(order) > spec["max_joints"]:
        raise ValueError(f"tier {tier!r} allows {spec['max_joints']} joints, got {len(order)}")

    arm_name = name or (f"{mesh_obj.name}_rig" if mesh_obj else f"humanoid_{tier}")
    arm_data = bpy.data.armatures.new(arm_name)
    arm = bpy.data.objects.new(arm_name, arm_data)
    bpy.context.scene.collection.objects.link(arm)
    arm["trino_tier"] = tier
    arm["trino_max_weights"] = spec["max_weights"]
    arm["trino_helpers"] = bool(helpers and tier == "full")

    for ob in bpy.context.selected_objects:
        ob.select_set(False)
    bpy.context.view_layer.objects.active = arm
    arm.select_set(True)
    bpy.ops.object.mode_set(mode='EDIT')

    ebones = {}
    for jname in order:
        eb = arm_data.edit_bones.new(jname)
        eb.head = kept[jname]["head"]
        eb.tail = kept[jname]["tail"]
        if (eb.tail - eb.head).length < 1e-4:
            eb.tail = eb.head + Vector((0.0, 0.0, 0.05))
        eb.align_roll(_z_hint(jname))
        eb.use_deform = True
        ebones[jname] = eb

    # Parent each bone to its nearest kept ancestor.
    for jname in order:
        p = HUMANOID_PARENTS.get(jname)
        while p is not None and p not in ebones:
            p = HUMANOID_PARENTS.get(p)
        if p is not None:
            ebones[jname].parent = ebones[p]
            ebones[jname].use_connect = False

    bpy.ops.object.mode_set(mode='OBJECT')

    if mesh_obj is not None:
        mesh_obj["trino_tier"] = tier
        mesh_obj["trino_max_weights"] = spec["max_weights"]
        mesh_obj.parent = arm
        mesh_obj.matrix_parent_inverse = arm.matrix_world.inverted()
        for m in list(mesh_obj.modifiers):
            if m.type == 'ARMATURE':
                mesh_obj.modifiers.remove(m)
        mod = mesh_obj.modifiers.new("Armature", 'ARMATURE')
        mod.object = arm
        weights_by_rule(mesh_obj, arm, limit=spec["max_weights"])

    return arm


def _ss(t):
    """Cubic smoothstep clamped to [0, 1]."""
    t = 0.0 if t <= 0.0 else (1.0 if t >= 1.0 else t)
    return t * t * (3.0 - 2.0 * t)


def _proj(p, a, b):
    ab = b - a
    d2 = ab.length_squared
    if d2 < 1e-12:
        return 0.0
    return (p - a).dot(ab) / d2


def _add_w(d, bone, w):
    if w > 1e-7:
        d[bone] = d.get(bone, 0.0) + float(w)


def _merge_scaled(dst, src, scale):
    if scale <= 1e-7:
        return
    for k, v in src.items():
        if v > 1e-7:
            dst[k] = dst.get(k, 0.0) + v * scale


def weights_by_rule(obj, arm, limit=None):
    """Assign deterministic, symmetric, tier-limited, normalized vertex weights
    from face `region` attributes, rings, and position along bones.

    Guarantees:
    - smooth blend across every joint's ring band;
    - no weight across body sides (left bones only on +X, right only on -X);
    - fingers weighted only by their own finger bones and their hand;
    - a thigh never pulls the opposite leg;
    - armpit and hip smoothly blended between trunk and limb;
    - helper/twist bones take a smooth share when present in `arm`;
    - limited to `limit` influences and normalized to sum 1.0 in Blender."""
    if isinstance(obj, str):
        obj = bpy.data.objects[obj]
    if isinstance(arm, str):
        arm = bpy.data.objects[arm]

    tier = arm.get("trino_tier") or obj.get("trino_tier") or "full"
    if limit is None:
        limit = int(arm.get("trino_max_weights") or HUMANOID_TIERS.get(tier, {}).get("max_weights", 4))
    limit = max(1, int(limit))

    me = obj.data
    n_verts = len(me.vertices)
    reg_names = json.loads(obj["trino_regions"]) if "trino_regions" in obj else ["none"]
    reg_attr = me.attributes.get("region")
    v_regs = [set() for _ in range(n_verts)]
    if reg_attr is not None:
        face_regs = [0] * len(me.polygons)
        reg_attr.data.foreach_get("value", face_regs)
        for poly, rid in zip(me.polygons, face_regs):
            rname = reg_names[rid] if 0 <= rid < len(reg_names) else "none"
            for vi in poly.vertices:
                v_regs[vi].add(rname)

    # Read rest bone endpoints in object local space (identical to armature space when at origin).
    to_obj = obj.matrix_world.inverted() @ arm.matrix_world
    bones = {}
    for b in arm.data.bones:
        h = to_obj @ b.head_local
        tl = to_obj @ b.tail_local
        d = tl - h
        ln = max(d.length, 1e-5)
        bones[b.name] = (h, tl, d / ln, ln)

    have = set(bones.keys())
    has_helpers = any(n in have for n, _, _, _ in HUMANOID_HELPERS)

    # Canonical left-side bone geometry (falling back cleanly on reduced tiers).
    def bget(name, fallback=None):
        if name in bones:
            return bones[name]
        if fallback and fallback in bones:
            return bones[fallback]
        return None

    hips_b = bget("hips")
    spine_b = bget("spine", "hips")
    chest_b = bget("chest", "spine")
    upper_b = bget("upperChest", "chest")
    neck_b = bget("neck", "upperChest")
    head_b = bget("head", "neck")

    sh_b = bget("leftShoulder")
    ua_b = bget("leftUpperArm")
    la_b = bget("leftLowerArm")
    ha_b = bget("leftHand")
    ul_b = bget("leftUpperLeg")
    ll_b = bget("leftLowerLeg")
    ft_b = bget("leftFoot")
    to_b = bget("leftToes")

    bs = max(0.2, hips_b[0].z / 0.9825) if hips_b else 1.0
    hs = max(0.2, (head_b[1].z - head_b[0].z) / 0.26) if head_b else bs

    # Spine vertical breakpoints (Z heights).
    z_hips = hips_b[0].z if hips_b else 0.98 * bs
    z_spine = spine_b[0].z if spine_b else 1.07 * bs
    z_chest = chest_b[0].z if chest_b else 1.17 * bs
    z_upper = upper_b[0].z if upper_b else 1.27 * bs
    z_neck = neck_b[0].z if neck_b else 1.45 * bs
    z_head = head_b[0].z if head_b else 1.50 * bs

    def spine_weights(z):
        """Smooth vertical chain weights along hips -> spine -> chest -> upperChest."""
        w = {}
        nodes = [
            ("hips", z_hips),
            ("spine", z_spine),
            ("chest", z_chest),
            ("upperChest", z_upper),
        ]
        # Piecewise smoothstep between consecutive joint heights.
        if z <= nodes[0][1]:
            w["hips"] = 1.0
            return w
        if z >= nodes[-1][1]:
            w["upperChest"] = 1.0
            return w
        for i in range(len(nodes) - 1):
            n0, z0 = nodes[i]
            n1, z1 = nodes[i + 1]
            if z0 <= z <= z1:
                span = max(z1 - z0, 1e-4)
                t = _ss((z - z0) / span)
                _add_w(w, n0, 1.0 - t)
                _add_w(w, n1, t)
                return w
        w["hips"] = 1.0
        return w

    # Precompute limb frames for left side.
    if ua_b and la_b:
        el_pos = la_b[0]
        el_ax = (ua_b[2] + la_b[2]).normalized()
        hw_el = 0.24 * min(ua_b[3], la_b[3])
        hw_wr = 0.16 * la_b[3]
    else:
        el_pos, el_ax, hw_el, hw_wr = Vector(), Vector((1, 0, 0)), 0.06 * bs, 0.03 * bs

    if ul_b and ll_b:
        kn_pos = ll_b[0]
        kn_ax = (ul_b[2] + ll_b[2]).normalized()
        hw_kn = 0.17 * min(ul_b[3], ll_b[3])
        hw_an = 0.11 * ll_b[3]
    else:
        kn_pos, kn_ax, hw_kn, hw_an = Vector(), Vector((0, 0, -1)), 0.07 * bs, 0.04 * bs

    sh_pos = ua_b[0] if ua_b else Vector((0.17 * bs, 0.0, 1.38 * bs))
    armpit_z = sh_pos.z - 0.095 * bs
    hip_pos = ul_b[0] if ul_b else Vector((0.09 * bs, 0.0, 0.93 * bs))

    FINGER_MAP = {
        "thumb": ("leftThumbMetacarpal", "leftThumbProximal", "leftThumbDistal"),
        "index": ("leftIndexProximal", "leftIndexIntermediate", "leftIndexDistal"),
        "middle": ("leftMiddleProximal", "leftMiddleIntermediate", "leftMiddleDistal"),
        "ring": ("leftRingProximal", "leftRingIntermediate", "leftRingDistal"),
        "little": ("leftLittleProximal", "leftLittleIntermediate", "leftLittleDistal"),
    }

    def eval_canonical(p, regs, is_midline):
        """Compute canonical weights assuming p.x >= 0 (left side or midline)."""
        w = {}

        # Normalize region names to canonical left side.
        cregs = set()
        for r in regs:
            if r.endswith("_r"):
                cregs.add(r[:-2] + "_l")
            else:
                cregs.add(r)

        # ---- 1. Eyeballs (isolated spheres) ----
        if "eyeball_l" in cregs:
            _add_w(w, "leftEye" if not is_midline else "head", 1.0)
            return w

        # ---- 2. Head & Neck ----
        head_only = {"scalp", "face", "ear_l", "socket_l", "lid_l", "mouth_ring", "lips", "mouth_bag"}
        if cregs & head_only and "neck" not in cregs and "jaw" not in cregs:
            _add_w(w, "head", 1.0)
            return w

        if "jaw" in cregs or "neck" in cregs or (cregs & head_only):
            # Smooth transition across upperChest -> neck -> head.
            z0 = z_neck - 0.035 * bs
            z1 = z_neck + 0.015 * bs
            z2 = z_head + 0.018 * hs
            if "jaw" in cregs and "neck" not in cregs and p.z >= z2:
                _add_w(w, "head", 1.0)
                return w
            if p.z <= z_neck:
                t = _ss((p.z - z0) / max(z_neck - z0, 1e-4))
                # If touching torso shoulder/chest, include spine blend.
                _add_w(w, "upperChest", 1.0 - 0.55 * t)
                _add_w(w, "neck", 0.55 * t)
            elif p.z <= z2:
                t = _ss((p.z - z_neck) / max(z2 - z_neck, 1e-4))
                if t < 0.45:
                    u = _ss(t / 0.45)
                    _add_w(w, "upperChest", 0.45 * (1.0 - u))
                    _add_w(w, "neck", 0.55 + 0.45 * u)
                else:
                    u = _ss((t - 0.45) / 0.55)
                    _add_w(w, "neck", 1.0 - u)
                    _add_w(w, "head", u)
            else:
                _add_w(w, "head", 1.0)
            # Optional jaw bone on lower chin/mouth if present in armature.
            if "jaw" in have and "jaw" in cregs and p.y < -0.02 * hs and p.z < z_head + 0.045 * hs:
                jw = 0.5 * _ss((-0.02 * hs - p.y) / (0.06 * hs))
                for k in list(w):
                    w[k] *= (1.0 - jw)
                _add_w(w, "jaw", jw)
            return w

        # ---- 3. Fingers (strictly own finger + palm, never neighbor finger) ----
        hit_fingers = [fn for fn in FINGER_MAP if f"{fn}_l" in cregs]
        if hit_fingers:
            # Deterministic single finger (web vertices belong to at most one finger).
            fn = sorted(hit_fingers)[0]
            b0n, b1n, b2n = FINGER_MAP[fn]
            if b0n in bones and b1n in bones and b2n in bones:
                b0, b1, b2 = bones[b0n], bones[b1n], bones[b2n]
                t0 = _proj(p, b0[0], b0[1])
                t1 = _proj(p, b1[0], b1[1])
                t2 = _proj(p, b2[0], b2[1])
                # Base blend with leftHand for palm/web boundary vertices.
                in_palm = ("palm_l" in cregs or "web_l" in cregs)
                if in_palm:
                    w_hand = 0.50 if "web_l" in cregs else 0.40
                    _add_w(w, "leftHand", w_hand)
                    _add_w(w, b0n, 1.0 - w_hand)
                    return w
                # Smooth bends across joint 0->1 and joint 1->2.
                s01 = (p - b1[0]).dot((b0[2] + b1[2]).normalized())
                s12 = (p - b2[0]).dot((b1[2] + b2[2]).normalized())
                hw01 = 0.24 * min(b0[3], b1[3])
                hw12 = 0.24 * min(b1[3], b2[3])
                if t0 < 0.25 and fn != "thumb":
                    # Feather gently from hand near knuckle base.
                    w_h = 0.20 * (1.0 - _ss(t0 / 0.25))
                    _add_w(w, "leftHand", w_h)
                    _add_w(w, b0n, 1.0 - w_h)
                elif s01 < hw01:
                    u = _ss((s01 / max(hw01, 1e-5)) * 0.5 + 0.5)
                    _add_w(w, b0n, 1.0 - u)
                    _add_w(w, b1n, u)
                elif s12 < hw12:
                    u = _ss((s12 / max(hw12, 1e-5)) * 0.5 + 0.5)
                    _add_w(w, b1n, 1.0 - u)
                    _add_w(w, b2n, u)
                else:
                    _add_w(w, b2n, 1.0)
                return w
            else:
                _add_w(w, "leftHand", 1.0)
                return w

        if "fingers_l" in cregs or "web_l" in cregs:
            _add_w(w, "leftHand", 1.0)
            return w

        # ---- 4. Palm & Wrist ----
        if "palm_l" in cregs or "wrist_l" in cregs:
            if la_b and ha_b:
                s_wr = (p - ha_b[0]).dot(la_b[2])
                u = _ss((s_wr / max(hw_wr, 1e-5)) * 0.5 + 0.5)
                w_fa = 1.0 - u
                w_ha = u
                if "twist_forearm_l" in have and w_fa > 1e-5:
                    _add_w(w, "twist_forearm_l", w_fa * 0.85)
                    _add_w(w, "leftLowerArm", w_fa * 0.15)
                else:
                    _add_w(w, "leftLowerArm", w_fa)
                _add_w(w, "leftHand", w_ha)
                if "help_wrist_l" in have:
                    bump = 0.28 * math.exp(-((s_wr / max(hw_wr * 0.65, 1e-5)) ** 2))
                    for k in list(w):
                        w[k] *= (1.0 - bump)
                    _add_w(w, "help_wrist_l", bump)
                return w
            _add_w(w, "leftHand", 1.0)
            return w

        # ---- 5. Forearm, Elbow, Upper Arm ----
        arm_regs = {"shoulder_l", "upper_arm_l", "elbow_l", "forearm_l"}
        if cregs & arm_regs:
            if ua_b and la_b:
                t_ua = _proj(p, ua_b[0], ua_b[1])
                t_la = _proj(p, la_b[0], la_b[1])
                s_el = (p - el_pos).dot(el_ax)
                s_wr = (p - ha_b[0]).dot(la_b[2]) if ha_b else -1.0

                # Split between upper arm and forearm across elbow band.
                if "forearm_l" in cregs and "elbow_l" not in cregs and s_el > hw_el:
                    w_ua, w_la = 0.0, 1.0
                elif ("shoulder_l" in cregs or "upper_arm_l" in cregs) and "elbow_l" not in cregs and s_el < -hw_el:
                    w_ua, w_la = 1.0, 0.0
                else:
                    u = _ss((s_el / max(hw_el, 1e-5)) * 0.5 + 0.5)
                    w_ua, w_la = 1.0 - u, u

                # Wrist transition at distal end of forearm.
                w_ha = 0.0
                if ha_b and w_la > 0.0 and s_wr > -hw_wr:
                    uw = _ss((s_wr / max(hw_wr, 1e-5)) * 0.5 + 0.5)
                    w_ha = w_la * uw
                    w_la *= (1.0 - uw)

                # Shoulder / armpit transition at proximal end of upper arm:
                # continuous lateral + height field shared with the torso shoulder zone,
                # so the armpit never spikes when raising the arm and the deltoid rolls
                # smoothly when lowering it.
                w_trunk = 0.0
                w_clav = 0.0
                if ("shoulder_l" in cregs or "shoulder" in cregs or p.x < sh_pos.x + 0.11 * bs) and w_ua > 0.0:
                    top_k = _ss((p.z - armpit_z) / max(sh_pos.z - armpit_z + 0.025 * bs, 1e-4))
                    dx = p.x - sh_pos.x
                    x_eff = dx + (0.018 * top_k - 0.024 * (1.0 - top_k)) * bs
                    u_sh = _ss((x_eff + 0.042 * bs) / (0.120 * bs))
                    # Distal upper arm is always full arm.
                    if t_ua > 0.35:
                        u_sh = max(u_sh, _ss((t_ua - 0.35) / 0.15))
                    rem = w_ua * (1.0 - u_sh)
                    w_ua *= u_sh
                    clav_k = 0.62 * top_k * _ss((p.x - 0.30 * sh_pos.x) / max(0.70 * sh_pos.x, 1e-4))
                    w_clav = rem * clav_k
                    w_trunk = rem - w_clav

                # Distribute upper-arm weight (with optional twist_upperarm_l).
                if "twist_upperarm_l" in have and w_ua > 1e-5:
                    tw = _ss((t_ua - 0.15) / 0.70)
                    _add_w(w, "leftUpperArm", w_ua * (1.0 - 0.75 * tw))
                    _add_w(w, "twist_upperarm_l", w_ua * (0.75 * tw))
                else:
                    _add_w(w, "leftUpperArm", w_ua)

                # Distribute forearm weight (with optional twist_forearm_l).
                if "twist_forearm_l" in have and w_la > 1e-5:
                    tw = _ss((t_la - 0.10) / 0.75)
                    _add_w(w, "leftLowerArm", w_la * (1.0 - 0.85 * tw))
                    _add_w(w, "twist_forearm_l", w_la * (0.85 * tw))
                else:
                    _add_w(w, "leftLowerArm", w_la)

                _add_w(w, "leftHand", w_ha)
                _add_w(w, "leftShoulder", w_clav)
                if w_trunk > 1e-5:
                    _merge_scaled(w, spine_weights(p.z), w_trunk)

                # Helper volume-preservation bones at elbow / shoulder.
                if "help_elbow_l" in have and abs(s_el) < hw_el * 1.2:
                    # Stronger on back/outer elbow (+Y) to keep olecranon volume at 120 deg.
                    back_k = 0.5 + 0.5 * _ss((p.y - el_pos.y + 0.01 * bs) / (0.04 * bs))
                    bump = 0.30 * back_k * math.exp(-((s_el / max(hw_el * 0.65, 1e-5)) ** 2))
                    for k in list(w):
                        w[k] *= (1.0 - bump)
                    _add_w(w, "help_elbow_l", bump)
                if "help_shoulder_l" in have and -0.10 < t_ua < 0.25:
                    top_k = _ss((p.z - (sh_pos.z - 0.03 * bs)) / (0.07 * bs))
                    bump = 0.28 * top_k * math.exp(-(((t_ua - 0.06) / 0.12) ** 2))
                    for k in list(w):
                        w[k] *= (1.0 - bump)
                    _add_w(w, "help_shoulder_l", bump)
                return w

        # ---- 6. Legs & Feet (strictly own leg + hips, never opposite leg) ----
        foot_regs = {"ankle_l", "heel_l", "foot_l", "ball_l", "toes_l"}
        leg_regs = {"thigh_l", "knee_l", "shin_l"} | foot_regs
        if cregs & leg_regs:
            if ul_b and ll_b and ft_b:
                t_ul = _proj(p, ul_b[0], ul_b[1])
                s_kn = (p - kn_pos).dot(kn_ax)
                an_z = ft_b[0].z
                toe_y = to_b[0].y if to_b else ft_b[1].y

                # Pure foot / ball / toes.
                if (cregs & {"foot_l", "ball_l", "toes_l"}) and "ankle_l" not in cregs and "heel_l" not in cregs and "shin_l" not in cregs:
                    if "toes_l" in cregs and "ball_l" not in cregs:
                        _add_w(w, "leftToes", 1.0)
                    elif "ball_l" in cregs or "toes_l" in cregs:
                        # Forward is -Y: blend foot -> toes across toe_y.
                        u = _ss(((toe_y - p.y) / (0.028 * bs)) * 0.5 + 0.5)
                        _add_w(w, "leftFoot", 1.0 - u)
                        _add_w(w, "leftToes", u)
                    else:
                        _add_w(w, "leftFoot", 1.0)
                    return w

                # Heel / ankle transition: keep sole flat on leftFoot.
                if cregs & {"ankle_l", "heel_l"}:
                    if p.z <= 0.032 * bs:
                        _add_w(w, "leftFoot", 1.0)
                        return w
                    u = _ss(((an_z + 0.015 * bs - p.z) / max(hw_an * 1.4, 1e-4)) * 0.5 + 0.5)
                    _add_w(w, "leftLowerLeg", 1.0 - u)
                    _add_w(w, "leftFoot", u)
                    return w

                # Thigh / Knee / Shin.
                if "shin_l" in cregs and "knee_l" not in cregs and s_kn > hw_kn:
                    w_ul, w_ll = 0.0, 1.0
                elif "thigh_l" in cregs and "knee_l" not in cregs and s_kn < -hw_kn:
                    w_ul, w_ll = 1.0, 0.0
                else:
                    u = _ss((s_kn / max(hw_kn, 1e-5)) * 0.5 + 0.5)
                    w_ul, w_ll = 1.0 - u, u

                # Hip / pelvis / crotch blend at top of thigh.
                w_hips = 0.0
                if w_ul > 0.0:
                    if "crotch" in cregs:
                        # Outer crotch seam: keep mostly hips so groin doesn't pull across.
                        w_hips = w_ul * 0.72
                        w_ul *= 0.28
                    elif "pelvis" in cregs:
                        # Pelvis-thigh rim: 45% inner to 58% outer on leg.
                        outer = _ss((p.x - 0.03 * bs) / max(0.11 * bs, 1e-4))
                        keep_leg = 0.44 + 0.16 * outer
                        w_hips = w_ul * (1.0 - keep_leg)
                        w_ul *= keep_leg
                    elif t_ul < 0.34:
                        # Smooth feather from pelvis seam (t_ul ~ 0.05) to full thigh (t_ul ~ 0.34).
                        u_hp = _ss((t_ul + 0.04) / 0.38)
                        # Inner thigh keeps slightly more hip influence than outer hip.
                        inner = 1.0 - _ss((p.x - 0.02 * bs) / max(0.12 * bs, 1e-4))
                        u_hp = min(1.0, max(0.0, u_hp - 0.10 * inner * (1.0 - u_hp)))
                        w_hips = w_ul * (1.0 - u_hp)
                        w_ul *= u_hp

                _add_w(w, "hips", w_hips)
                _add_w(w, "leftUpperLeg", w_ul)
                _add_w(w, "leftLowerLeg", w_ll)

                if "help_knee_l" in have and abs(s_kn) < hw_kn * 1.2:
                    # Stronger on front kneecap (-Y) to keep patella volume at 120 deg.
                    front_k = 0.5 + 0.5 * _ss((kn_pos.y - p.y + 0.01 * bs) / (0.05 * bs))
                    bump = 0.30 * front_k * math.exp(-((s_kn / max(hw_kn * 0.65, 1e-5)) ** 2))
                    for k in list(w):
                        w[k] *= (1.0 - bump)
                    _add_w(w, "help_knee_l", bump)
                return w

        # ---- 7. Torso (pelvis, crotch, waist, chest, shoulder) ----
        if "crotch" in cregs:
            _add_w(w, "hips", 1.0)
            return w

        sw = spine_weights(p.z)
        _merge_scaled(w, sw, 1.0)

        if not is_midline:
            # Pelvis lower side feathers gently into hip joint.
            if "pelvis" in cregs and p.z < hip_pos.z + 0.035 * bs:
                lat = _ss((p.x - 0.025 * bs) / max(0.10 * bs, 1e-4))
                low = _ss((hip_pos.z + 0.035 * bs - p.z) / max(0.09 * bs, 1e-4))
                w_leg = 0.28 * lat * low
                if w_leg > 1e-4:
                    for k in list(w):
                        w[k] *= (1.0 - w_leg)
                    _add_w(w, "leftUpperLeg", w_leg)

            # Torso shoulder region around arm hole uses the same continuous lateral+height
            # field as shoulder_l so there is no discontinuity at the hole border.
            if ("shoulder" in cregs or ("chest" in cregs and p.z > armpit_z - 0.04 * bs)) and ua_b:
                top_k = _ss((p.z - armpit_z) / max(sh_pos.z - armpit_z + 0.025 * bs, 1e-4))
                dx = p.x - sh_pos.x
                x_eff = dx + (0.018 * top_k - 0.024 * (1.0 - top_k)) * bs
                w_arm = _ss((x_eff + 0.042 * bs) / (0.120 * bs)) * _ss((p.x - 0.55 * sh_pos.x) / max(0.40 * sh_pos.x, 1e-4))
                clav_k = 0.62 * top_k * _ss((p.x - 0.30 * sh_pos.x) / max(0.70 * sh_pos.x, 1e-4))
                w_clav = (1.0 - w_arm) * clav_k * _ss((p.z - (armpit_z - 0.02 * bs)) / (0.09 * bs))
                take = min(0.95, w_arm + w_clav)
                if take > 1e-4:
                    for k in list(w):
                        w[k] *= (1.0 - take)
                    _add_w(w, "leftShoulder", w_clav)
                    _add_w(w, "leftUpperArm", w_arm)

        return w

    # Prepare clean vertex groups for every bone in the armature.
    for vg in list(obj.vertex_groups):
        obj.vertex_groups.remove(vg)
    vgroups = {b.name: obj.vertex_groups.new(name=b.name) for b in arm.data.bones}

    # Resolve any bone name not present in `arm` to its nearest kept swallow/parent.
    def resolve_bone(bname):
        cur = bname
        if cur in have:
            return cur
        sw = swallow_target(tier, cur)
        if sw in have:
            return sw
        p = HUMANOID_PARENTS.get(cur)
        while p is not None and p not in have:
            p = HUMANOID_PARENTS.get(p)
        return p if p in have else ("hips" if "hips" in have else arm.data.bones[0].name)

    for vi, v in enumerate(me.vertices):
        co = v.co
        is_right = co.x < -1e-5
        is_midline = abs(co.x) <= 1e-5
        # Canonical coordinates on +X for exact L/R symmetry.
        cp = Vector((abs(co.x), co.y, co.z))
        raw = eval_canonical(cp, v_regs[vi], is_midline)

        # Mirror bone names for right side, and guard against cross-side leakage.
        mapped = {}
        for bname, val in raw.items():
            if val <= 1e-7:
                continue
            target = _mirror_bone(bname) if is_right else bname
            if is_midline and _bone_side(target) is not None:
                continue
            if is_right and _bone_side(target) == "l":
                continue
            if (not is_right and not is_midline) and _bone_side(target) == "r":
                continue
            resolved = resolve_bone(target)
            mapped[resolved] = mapped.get(resolved, 0.0) + val

        if not mapped:
            mapped[resolve_bone("hips")] = 1.0

        # Limit to tier's max influences (deterministic tie-break by bone name) and normalize.
        items = sorted(mapped.items(), key=lambda kv: (-kv[1], kv[0]))[:limit]
        total = sum(val for _, val in items)
        if total <= 1e-12:
            items = [(resolve_bone("hips"), 1.0)]
            total = 1.0
        for bname, val in items:
            vgroups[bname].add([vi], val / total, 'REPLACE')

    me.update()
    return weights_report(obj, limit=limit)


def weights_report(obj, limit=None):
    """Audit vertex weights on `obj`:
    - unweighted: vertices with zero total weight;
    - bad_sum: vertices whose weights do not sum to 1.0 (tol 1e-3);
    - over_limit: vertices with more than `limit` non-zero influences;
    - cross_side: vertices pulled by a bone on the opposite side of X = 0;
    - sides_differ: left/right mirror vertex pairs with mismatched weights."""
    if isinstance(obj, str):
        obj = bpy.data.objects[obj]
    if limit is None:
        limit = int(obj.get("trino_max_weights") or 4)
        for m in obj.modifiers:
            if m.type == 'ARMATURE' and m.object is not None and "trino_max_weights" in m.object:
                limit = int(m.object["trino_max_weights"])
                break
    limit = int(limit)

    me = obj.data
    gnames = [g.name for g in obj.vertex_groups]
    unweighted, bad_sum, over_limit, cross_side = [], [], [], []
    v_weights = []

    for v in me.vertices:
        ws = {}
        for g in v.groups:
            if g.weight > 1e-6 and 0 <= g.group < len(gnames):
                ws[gnames[g.group]] = g.weight
        v_weights.append(ws)
        total = sum(ws.values())
        if not ws or total <= 1e-6:
            unweighted.append(v.index)
        else:
            if abs(total - 1.0) > 1e-3:
                bad_sum.append(v.index)
            if len(ws) > limit:
                over_limit.append(v.index)
            if v.co.x > 1e-4:
                if any(_bone_side(bn) == "r" for bn in ws):
                    cross_side.append(v.index)
            elif v.co.x < -1e-4:
                if any(_bone_side(bn) == "l" for bn in ws):
                    cross_side.append(v.index)

    # Left/right symmetry check via spatial hash of rounded coordinates.
    right_lookup = {}
    for v in me.vertices:
        if v.co.x < -1e-4:
            key = (round(-v.co.x, 4), round(v.co.y, 4), round(v.co.z, 4))
            right_lookup.setdefault(key, []).append(v.index)

    sides_differ = []
    for v in me.vertices:
        if v.co.x <= 1e-4:
            continue
        key = (round(v.co.x, 4), round(v.co.y, 4), round(v.co.z, 4))
        matches = right_lookup.get(key)
        if not matches:
            continue
        # Pick closest mirror vertex in case two share a cell.
        vi_r = min(matches, key=lambda idx: (
            (me.vertices[idx].co.x + v.co.x) ** 2
            + (me.vertices[idx].co.y - v.co.y) ** 2
            + (me.vertices[idx].co.z - v.co.z) ** 2
        ))
        wl = v_weights[v.index]
        wr = v_weights[vi_r]
        mirrored_l = {_mirror_bone(k): val for k, val in wl.items()}
        all_keys = set(mirrored_l) | set(wr)
        if any(abs(mirrored_l.get(k, 0.0) - wr.get(k, 0.0)) > 1e-3 for k in all_keys):
            sides_differ.append((v.index, vi_r))

    counts = {
        "unweighted": len(unweighted),
        "bad_sum": len(bad_sum),
        "over_limit": len(over_limit),
        "cross_side": len(cross_side),
        "sides_differ": len(sides_differ),
    }
    return {
        "ok": all(c == 0 for c in counts.values()),
        "tier": obj.get("trino_tier"),
        "limit": limit,
        "vertices": len(me.vertices),
        "counts": counts,
        "unweighted": unweighted,
        "bad_sum": bad_sum,
        "over_limit": over_limit,
        "cross_side": cross_side,
        "sides_differ": sides_differ,
    }


def parts_rig(parts, arm):
    """Bind rigid part objects (from `body_tools.body_parts`) to `arm`: each
    object gets weight 1.0 on its `trino_joint` bone (swallowed to `parts` tier
    if needed) and an ARMATURE modifier so Blender exports a single shared skin
    with exact VRM bone names and 0 blended vertices (N64-ready)."""
    if isinstance(arm, str):
        arm = bpy.data.objects[arm]
    tier = arm.get("trino_tier") or "parts"
    have = {b.name for b in arm.data.bones}
    bound = []
    for item in parts:
        o = bpy.data.objects[item] if isinstance(item, str) else item
        raw_joint = o.get("trino_joint")
        if not raw_joint:
            raise ValueError(f"part {o.name!r} has no `trino_joint` property")
        target = raw_joint if raw_joint in have else swallow_target(tier, raw_joint)
        while target not in have and target is not None:
            target = HUMANOID_PARENTS.get(target)
        if not target or target not in have:
            raise ValueError(f"part {o.name!r}: joint {raw_joint!r} not in armature {arm.name!r}")
        for vg in list(o.vertex_groups):
            o.vertex_groups.remove(vg)
        vg = o.vertex_groups.new(name=target)
        vg.add(list(range(len(o.data.vertices))), 1.0, 'REPLACE')
        for m in list(o.modifiers):
            if m.type == 'ARMATURE':
                o.modifiers.remove(m)
        o.parent = arm
        o.matrix_parent_inverse = arm.matrix_world.inverted()
        mod = o.modifiers.new("Armature", 'ARMATURE')
        mod.object = arm
        o["trino_tier"] = tier
        o["trino_max_weights"] = 1
        bound.append((o.name, target))
    return {"armature": arm.name, "tier": tier, "parts": bound}
