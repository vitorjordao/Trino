# Clips made by code on the standard humanoid (issue #395): walk, run, idle and
# wave, for any proportions, on every tier.
#
# Load after rig_tools.py: exec(open(r"<repo>/tools/blender/humanoid_clips.py", encoding="utf-8").read(), ns)
#
#   acts = ns["build_clips"](arm)                        # {"idle": action, "walk": ..., "run": ..., "wave": ...}
#   small = {n: ns["transfer_action"](arm, a, low_arm) for n, a in acts.items()}   # the same clips on a smaller tier
#   ns["stash_armature_clips"](arm, acts)                # one NLA track per clip, then trino_export.export_glb
#
# A CLIP IS A TABLE (HUMANOID_CLIPS): degrees by phase for the trunk, arms and fingers,
# and a gait for the feet. The legs are not in it: two-bone IK puts each ankle
# where the foot's own table says, so the same table fits an adult and a child.
#
# - Phase 0 is the left foot's strike; the right side plays half a cycle later.
# - Angles are about the bone's own axes (crates/asset-pipeline/src/humanoid.skeleton.ron):
#   +X bends (trunk forward, elbow and fingers closed), +Y turns along the bone,
#   +Z raises an arm. They are written for the LEFT side; the right one takes
#   Y and Z with the other sign.
# - On the ground a foot moves back at one speed, the clip's stride speed, and
#   rolls: over the heel at the strike, over the ball at the push. What touches
#   the ground never slides, which is what `model inspect --anim` measures.
# - The hips sink just as much as the legs need to reach both ends of the step.
# - Frame counts are even, so that a 15 fps bake lands on whole frames.
import bpy, math
from mathutils import Euler, Matrix, Quaternion, Vector

CLIP_FPS = 30
HAND_RELAXED = {"IndexProximal": (13, 0, 0), "IndexIntermediate": (19, 0, 0), "IndexDistal": (10, 0, 0),
           "MiddleProximal": (15, 0, 0), "MiddleIntermediate": (21, 0, 0), "MiddleDistal": (10, 0, 0),
           "RingProximal": (18, 0, 0), "RingIntermediate": (24, 0, 0), "RingDistal": (12, 0, 0),
           "LittleProximal": (22, 0, 0), "LittleIntermediate": (26, 0, 0), "LittleDistal": (14, 0, 0),
           "ThumbMetacarpal": (0, 0, -8), "ThumbProximal": (6, 0, 0), "ThumbDistal": (10, 0, 0)}
HAND_LOOSE_FIST = {k: ((14, 0, 6) if k == "ThumbMetacarpal" else (28, 0, 0) if k.startswith("Thumb")
                  else (52, 0, 0) if k.endswith("Proximal") else (66, 0, 0) if k.endswith("Intermediate") else (38, 0, 0))
              for k in HAND_RELAXED}

# A channel is a number or [(phase, degrees), ...], smooth and without overshoot.
HUMANOID_CLIPS = {
    "walk": {
        "frames": 30, "loop": True, "apart": 0.5,
        # Lengths are shares of the leg (hip to ankle): ground covered by a cycle, how high a foot swings, the hips' path.
        "gait": {"stride": 1.20, "stance": 0.60, "lift": 0.10, "ahead": 0.0,
                 "pitch": [(0.0, -18), (0.10, 0), (0.34, 0), (0.60, 36), (0.67, 42), (0.80, 8), (0.92, -16)]},
        "hips": {"bob": 0.040, "low_at": 0.05, "sway": 0.022, "sway_at": 0.28},
        "pose": {
            "hips": (3, [(0.0, -5), (0.5, 5)], [(0.17, 3), (0.67, -3)]),
            "spine": (1, [(0.0, 3), (0.5, -3)], [(0.17, -2), (0.67, 2)]),
            "chest": (1, [(0.0, 4), (0.5, -4)], [(0.17, -1.5), (0.67, 1.5)]),
            "upperChest": (0, [(0.0, 3), (0.5, -3)], 0),
            "neck": (-1, [(0.0, -2), (0.5, 2)], 0),
            "head": (-3, [(0.0, -3), (0.5, 3)], 0),
            "Shoulder": ([(0.0, -3), (0.5, 4)], 0, -2),
            "UpperArm": ([(0.0, -24), (0.5, 20)], 0, -36),
            "LowerArm": ([(0.02, 10), (0.55, 30)], 8, 0),
            "Hand": (0, 0, [(0.10, 4), (0.60, -5)]),
            **HAND_RELAXED,
        },
    },
    "run": {
        "frames": 20, "loop": True, "apart": 0.5,
        "gait": {"stride": 2.30, "stance": 0.35, "lift": 0.24, "ahead": -0.05,
                 "pitch": [(0.0, -8), (0.06, 0), (0.17, 0), (0.35, 42), (0.46, 66), (0.68, 34), (0.86, -8)]},
        "hips": {"bob": 0.075, "low_at": 0.17, "sway": 0.012, "sway_at": 0.17},
        "pose": {
            "hips": (9, [(0.0, -8), (0.5, 8)], [(0.17, 3), (0.67, -3)]),
            "spine": (4, [(0.0, 5), (0.5, -5)], [(0.17, -2), (0.67, 2)]),
            "chest": (3, [(0.0, 7), (0.5, -7)], [(0.17, -1), (0.67, 1)]),
            "upperChest": (2, [(0.0, 5), (0.5, -5)], 0),
            "neck": (-5, [(0.0, -4), (0.5, 4)], 0),
            "head": (-9, [(0.0, -5), (0.5, 5)], 0),
            "Shoulder": ([(0.0, -6), (0.5, 8)], 0, 2),
            "UpperArm": ([(0.0, -52), (0.5, 26)], [(0.0, 0), (0.5, 14)], -30),
            "LowerArm": ([(0.0, 78), (0.5, 100)], 10, 0),
            "Hand": (6, 0, 0),
            **HAND_LOOSE_FIST,
        },
    },
    "idle": {
        "frames": 60, "loop": True, "apart": 0.0,
        "hips": {"bob": 0.004, "low_at": 0.0, "bobs": 1, "sway": 0.010, "sway_at": 0.25, "sink": 0.008},
        "pose": {
            "hips": (1, [(0.25, 1.5), (0.75, -1.5)], [(0.25, 1), (0.75, -1)]),
            "spine": ([(0.0, 1), (0.45, 0)], [(0.25, -1), (0.75, 1)], [(0.25, -1), (0.75, 1)]),
            "chest": ([(0.0, 1.5), (0.45, -1)], 0, 0),
            "upperChest": ([(0.0, 1), (0.45, -1.5)], 0, 0),
            "neck": ([(0.0, -1), (0.45, 1)], [(0.2, 1), (0.7, -2)], 0),
            "head": ([(0.0, -2), (0.5, 0)], [(0.2, 2), (0.7, -4)], [(0.3, 1), (0.8, -1)]),
            "Shoulder": (0, 0, [(0.0, -3), (0.45, 0)]),
            "UpperArm": ([(0.0, 0), (0.5, 2)], 0, [(0.0, -36), (0.45, -34.5)]),
            "LowerArm": ([(0.05, 12), (0.55, 15)], 6, 0),
            **HAND_RELAXED,
        },
    },
    "wave": {
        "frames": 60, "loop": False, "apart": 0.0,
        "hips": {"bob": 0.0, "low_at": 0.0, "sway": 0.018, "sway_at": 0.5, "sway_from": 0.0, "sink": 0.008},
        "pose": {
            "hips": (1, 0, [(0, 0), (0.25, 1.5), (0.75, 1.5), (1, 0)]),
            "spine": (0, 0, [(0, 0), (0.25, 1.5), (0.75, 1.5), (1, 0)]),
            "chest": (0, [(0, 0), (0.25, -3), (0.75, -3), (1, 0)], [(0, 0), (0.25, 2), (0.75, 2), (1, 0)]),
            "head": (-1, [(0, 0), (0.25, -3), (0.75, -3), (1, 0)], [(0, 0), (0.25, -7), (0.75, -7), (1, 0)]),
            "Shoulder": (0, 0, -3), "UpperArm": (0, 0, -36), "LowerArm": (12, 6, 0),
            **HAND_RELAXED,
            # The right arm goes up and out, turned so that the elbow folds upward, and the forearm waves.
            "rightShoulder": (0, 0, [(0, -3), (0.24, 12), (0.76, 12), (1, -3)]),
            "rightUpperArm": (0, [(0, 0), (0.22, -84), (0.78, -84), (1, 0)], [(0, -36), (0.24, 38), (0.76, 38), (1, -36)]),
            "rightLowerArm": ([(0, 12), (0.20, 84), (0.30, 104), (0.40, 66), (0.50, 104), (0.60, 66), (0.70, 104), (0.80, 80), (1, 12)], 0, 0),
            "rightHand": (0, 0, [(0, 0), (0.20, 0), (0.33, 12), (0.43, -12), (0.53, 12), (0.63, -12), (0.73, 10), (0.84, 0), (1, 0)]),
            **{f"right{k}": ([(0, v[0]), (0.22, 3), (0.78, 3), (1, v[0])], 0, 0) for k, v in HAND_RELAXED.items()},
        },
    },
}


# ---- curves -----------------------------------------------------------------
def clip_curve(keys, u, loop):
    """A channel at phase `u`: a number, or keys joined by monotone cubics (no
    overshoot past a key), around the cycle when it loops."""
    if not isinstance(keys, (list, tuple)):
        return float(keys)
    ks = [(float(a), float(b)) for a, b in keys]
    if loop:
        u %= 1.0
        ks = [(p - 1.0, v) for p, v in ks] + ks + [(p + 1.0, v) for p, v in ks]
    if u <= ks[0][0]:
        return ks[0][1]
    if u >= ks[-1][0]:
        return ks[-1][1]
    i = max(k for k in range(len(ks) - 1) if ks[k][0] <= u)

    def grade(k):
        return (ks[k + 1][1] - ks[k][1]) / (ks[k + 1][0] - ks[k][0])

    def slope(k):
        if k == 0 or k == len(ks) - 1:
            return 0.0
        a, b = grade(k - 1), grade(k)
        return 0.0 if a * b <= 0.0 else 2.0 * a * b / (a + b)

    h = ks[i + 1][0] - ks[i][0]
    t = (u - ks[i][0]) / h
    a, b, m0, m1 = ks[i][1], ks[i + 1][1], slope(i) * h, slope(i + 1) * h
    return ((2 * t ** 3 - 3 * t ** 2 + 1) * a + (t ** 3 - 2 * t ** 2 + t) * m0 + (3 * t ** 2 - 2 * t ** 3) * b + (t ** 3 - t ** 2) * m1)


# ---- the pose, without Blender's evaluation ----------------------------------
class _ClipFk:
    """A pose of `arm` worked out here: exact, and much faster than asking
    Blender to evaluate a skinned mesh for every bone of every frame."""

    def __init__(self, arm):
        self.rest = {b.name: b.matrix_local.copy() for b in arm.data.bones}
        self.parent = {b.name: (b.parent.name if b.parent else None) for b in arm.data.bones}
        self.order = []

        def visit(b):
            self.order.append(b.name)
            for c in b.children:
                visit(c)

        for b in arm.data.bones:
            if b.parent is None:
                visit(b)
        self.local = {n: (self.rest[p].inverted() @ self.rest[n] if p else self.rest[n].copy()) for n, p in self.parent.items()}
        self.q = {n: Quaternion() for n in self.order}
        self.move = Vector()  # the hips' way from rest, in the armature's space
        self.world = {}

    def update(self):
        for n in self.order:
            p = self.parent[n]
            m = (self.world[p] @ self.local[n]) if p else self.local[n].copy()
            if n == "hips":
                m = Matrix.Translation(self.move) @ m
            self.world[n] = m @ self.q[n].to_matrix().to_4x4()

    def turn(self, name, rot):
        """Give `name` the orientation `rot` (3x3, armature space); its parents
        must be up to date. Refreshes that bone alone."""
        p = self.parent[name]
        base = self.world[p] @ self.local[name] if p else self.local[name].copy()
        if name == "hips":
            base = Matrix.Translation(self.move) @ base
        self.q[name] = (base.to_3x3().inverted() @ rot).to_quaternion().normalized()
        self.world[name] = base @ self.q[name].to_matrix().to_4x4()

    def head(self, name):
        return self.world[name].translation.copy()

    def rest_rot(self, name):
        return self.rest[name].to_3x3()


def _clip_aim(y_dir, z_hint):
    """The orientation with +Y along `y_dir` and +Z as near `z_hint` as it goes."""
    y = y_dir.normalized()
    z = (z_hint - y * z_hint.dot(y)).normalized()
    x = y.cross(z)
    return Matrix((x, y, z)).transposed()


def _clip_leg(fk, side, ankle, foot_rot):
    """Two-bone IK: the ankle at `ankle`, the knee forward and a little out,
    the foot at `foot_rot`. Returns what is missing when the leg is too short."""
    up, low, foot = f"{side}UpperLeg", f"{side}LowerLeg", f"{side}Foot"
    a, k, b = (fk.rest[n].translation for n in (up, low, foot))
    l1, l2 = (k - a).length, (b - k).length
    hip = fk.head(up)
    way = ankle - hip
    d = max(abs(l1 - l2) + 1e-5, min(way.length, (l1 + l2) * 0.9999))
    axis = way.normalized()
    pole = Vector((0.06 if side == "left" else -0.06, -1.0, 0.0))
    pole = (pole - axis * pole.dot(axis)).normalized()
    c = max(-1.0, min(1.0, (l1 * l1 + d * d - l2 * l2) / (2 * l1 * d)))
    knee = hip + axis * (l1 * c) + pole * (l1 * math.sqrt(1 - c * c))
    end = hip + axis * d
    fk.turn(up, _clip_aim(knee - hip, -pole))
    fk.turn(low, _clip_aim(end - knee, -pole))
    fk.turn(foot, foot_rot)
    return (ankle - end).length


# ---- feet -------------------------------------------------------------------
def _clip_sole_points(arm):
    """{side: the bound meshes' vertices under the ankle, at rest}."""
    out = {}
    to_arm = arm.matrix_world.inverted()
    pts = [to_arm @ o.matrix_world @ v.co for o in bpy.data.objects if o.type == 'MESH'
           and any(m.type == 'ARMATURE' and m.object == arm for m in o.modifiers) for v in o.data.vertices]
    for side, s in (("left", 1.0), ("right", -1.0)):
        top = 0.5 * arm.data.bones[f"{side}Foot"].head_local.z
        out[side] = [p for p in pts if p.z < top and p.x * s > 0]
    return out


def _clip_soles(arm):
    """Where each foot stands at rest: y of the heel, of the ball and of the toes'
    tip, read from the bound meshes, or guessed from the bones without one."""
    out = {}
    points = _clip_sole_points(arm)
    for side, near in points.items():
        ankle = arm.data.bones[f"{side}Foot"].head_local
        ball = arm.data.bones[f"{side}Foot"].tail_local.y
        ys = [p.y for p in near if p.z < 0.12 * ankle.z] or [ankle.y + 0.5 * ankle.z, ball - 0.7 * ankle.z]
        out[side] = (max(ys), ball, min(ys))
    return out


def _clip_quintic(s):
    return s * s * s * (10.0 - 15.0 * s + 6.0 * s * s)


def _clip_foot_at(p, gait, leg):
    """One foot at its own phase `p` (0 = strike): how far behind its rest place
    it is, how high, its pitch in degrees (+ = heel up) and how much its toes follow it."""
    stride, stance = gait["stride"] * leg, gait["stance"]
    pitch = clip_curve(gait["pitch"], p, True)
    y = (p - 0.5 * stance) * stride - gait["ahead"] * leg
    if p <= stance + 1e-9:
        return y, 0.0, pitch, 0.0
    # In the air it leaves and lands with the ground's own speed and gains one stride.
    s = (p - stance) / (1.0 - stance)
    return y - stride * _clip_quintic(s), gait["lift"] * leg * math.sin(math.pi * s), pitch, _clip_quintic(min(1.0, s / 0.45))


def _clip_feet(fk, clip, u, leg, soles):
    """{side: (ankle, foot orientation, toes' orientation)} at phase `u`."""
    out = {}
    for side, off in (("left", 0.0), ("right", 0.5)):
        rest = fk.rest[f"{side}Foot"].translation
        rot = fk.rest_rot(f"{side}Foot")
        toes = fk.rest_rot(f"{side}Toes") if f"{side}Toes" in fk.rest else None
        if "gait" not in clip:
            out[side] = (rest.copy(), rot, toes)
            continue
        y, lift, pitch, follow = _clip_foot_at((u + off) % 1.0, clip["gait"], leg)
        heel, ball, tip = soles[side]
        # A foot without toes rolls over its tip.
        pivot = Vector((rest.x, heel if pitch < 0 else ball if toes else tip, 0.0))
        roll = Matrix.Rotation(math.radians(pitch), 3, 'X')
        ankle = pivot + roll @ (rest - pivot) + Vector((0.0, y, lift))
        bend = Matrix.Rotation(math.radians(pitch if pitch < 0 else pitch * follow), 3, 'X')
        out[side] = (ankle, roll @ rot, bend @ toes if toes else None)
    return out


# ---- building ---------------------------------------------------------------
def _clip_euler(x, y, z):
    return Euler((math.radians(x), math.radians(y), math.radians(z)), 'XYZ').to_quaternion()


def _clip_angles(clip, u):
    """{joint: quaternion} of the table at phase `u`, both sides."""
    out = {}
    for name, chans in clip["pose"].items():
        if name[0].islower():
            s = -1.0 if name.startswith("right") else 1.0
            x, y, z = (clip_curve(c, u, clip["loop"]) for c in chans)
            out[name] = _clip_euler(x, y * s, z * s)
        else:
            for side, s, off in (("left", 1.0, 0.0), ("right", -1.0, clip["apart"])):
                x, y, z = (clip_curve(c, u + off, clip["loop"]) for c in chans)
                out.setdefault(f"{side}{name}", _clip_euler(x, y * s, z * s))
    for name, chans in clip["pose"].items():  # a side written apart wins over the pair
        if name.startswith("right") or name.startswith("left"):
            s = -1.0 if name.startswith("right") else 1.0
            x, y, z = (clip_curve(c, u, clip["loop"]) for c in chans)
            out[name] = _clip_euler(x, y * s, z * s)
    return out


def _clip_apply(fk, angles):
    """The table onto the bones there are: a joint this tier doesn't have adds
    its turn to the one that swallows it."""
    for n in fk.order:
        fk.q[n] = Quaternion()
    for name in HUMANOID_PARENTS:  # parents first
        if name in angles:
            to = name
            while to not in fk.q:
                to = HUMANOID_PARENTS[to]
            if to == name or not any(f in name for f in ("Thumb", "Index", "Middle", "Ring", "Little")):
                fk.q[to] = fk.q[to] @ angles[name]


def _clip_hips_path(clip, u, leg):
    h = clip["hips"]
    n = h.get("bobs", 2)
    z = -h["bob"] * leg * 0.5 * (1 + math.cos(2 * math.pi * n * (u - h["low_at"])))
    if clip["loop"]:
        x = h["sway"] * math.cos(2 * math.pi * (u - h["sway_at"]))
    else:
        x = h["sway"] * math.sin(math.pi * u) ** 2
    # A clip that isn't on its feet all along: how far back and down, in legs.
    y, down = (clip_curve(h.get(k, 0.0), u, clip["loop"]) for k in ("back", "down"))
    return Vector((x * leg, y * leg, z - down * leg))


def _clip_write(arm, name, frames, fps):
    """`frames` = [({bone: quaternion}, hips' way)] as an action, linear keys.
    It replaces the one made before for this armature, never another character's
    of the same name (Blender then calls this one `walk.001`: the file has the
    track's name, `stash_armature_clips`)."""
    for old in [a for a in bpy.data.actions if a.get("trino_clip") == name and a.get("trino_rig") == arm.name]:
        bpy.data.actions.remove(old)
    act = bpy.data.actions.new(name)
    act["trino_clip"], act["trino_rig"] = name, arm.name
    act.use_fake_user = True
    _set_action(arm, act)
    sc = bpy.context.scene
    sc.render.fps, sc.render.fps_base = int(fps), 1.0
    hips_inv = arm.data.bones["hips"].matrix_local.to_3x3().inverted()
    last = {}
    for f, (quats, move) in enumerate(frames):
        for n, q in quats.items():
            pb = arm.pose.bones[n]
            pb.rotation_mode = 'QUATERNION'
            if n in last and q.dot(last[n]) < 0.0:
                q = -q
            last[n] = q
            pb.rotation_quaternion = q
            pb.keyframe_insert("rotation_quaternion", frame=f)
        arm.pose.bones["hips"].location = hips_inv @ move
        arm.pose.bones["hips"].keyframe_insert("location", frame=f)
    for fc in _fcurves(act):
        for k in fc.keyframe_points:
            k.interpolation = 'LINEAR'
    sc.frame_start, sc.frame_end = 0, max(sc.frame_end, len(frames) - 1)
    arm.animation_data.action = None
    reset_pose(arm)
    return act


def reset_pose(arm):
    for pb in arm.pose.bones:
        pb.rotation_mode = 'QUATERNION'
        pb.rotation_quaternion = Quaternion()
        pb.location = (0.0, 0.0, 0.0)
        pb.scale = (1.0, 1.0, 1.0)


def build_clip(arm, name, fps=CLIP_FPS, clip=None):
    """The clip `name` of HUMANOID_CLIPS (or the table `clip`) as an action of `arm`."""
    if isinstance(arm, str):
        arm = bpy.data.objects[arm]
    clip = clip or HUMANOID_CLIPS[name]
    fk = _ClipFk(arm)
    a, k, b = (fk.rest[f"left{n}"].translation for n in ("UpperLeg", "LowerLeg", "Foot"))
    leg = (k - a).length + (b - k).length
    soles = _clip_soles(arm)
    n = max(2, round(clip["frames"] * fps / CLIP_FPS))
    plan = []
    sink = clip["hips"].get("sink", 0.0) * leg
    for f in range(n + 1):
        u = 0.0 if clip["loop"] and f == n else f / n
        _clip_apply(fk, _clip_angles(clip, u))
        fk.move = _clip_hips_path(clip, u, leg)
        fk.update()
        feet = _clip_feet(fk, clip, u, leg, soles)
        # Down until both ankles are within reach.
        for side, (ankle, _, _) in feet.items():
            hip = fk.head(f"{side}UpperLeg")
            flat = (hip - ankle).xy.length
            reach = (0.992 * leg) ** 2 - flat * flat
            if reach <= 0:
                raise ValueError(f"clip {name!r}: the stride is longer than the legs reach")
            sink = max(sink, hip.z - ankle.z - math.sqrt(reach))
        plan.append((u, feet))
    out = []
    for u, feet in plan:
        _clip_apply(fk, _clip_angles(clip, u))
        fk.move = _clip_hips_path(clip, u, leg) - Vector((0.0, 0.0, sink))
        fk.update()
        for side, (ankle, rot, toes) in feet.items():
            _clip_leg(fk, side, ankle, rot)
            if toes:
                fk.turn(f"{side}Toes", toes)
        out.append(({n: q.copy() for n, q in fk.q.items()}, fk.move.copy()))
    act = _clip_write(arm, name, out, fps)
    if "gait" in clip:
        act["trino_stride_speed"] = clip["gait"]["stride"] * leg * fps / n
    return act


def build_clips(arm, clips=("idle", "walk", "run", "wave"), fps=CLIP_FPS):
    """{name: action} of every clip of `clips`."""
    return {name: build_clip(arm, name, fps) for name in clips}


# ---- one source, smaller skeletons --------------------------------------------
def transfer_action(src, action, dst, name=None):
    """The same clip on a smaller skeleton of the same body: every kept joint
    turns as it does in `src`, so what a swallowed one added is in its parent's
    children; the trunk of a tier without `upperChest` takes half its turn.
    A foot that lost its toes rolls over their tip: it rises instead of
    sinking them, and the tip stays where the toes stood."""
    src = bpy.data.objects[src] if isinstance(src, str) else src
    dst = bpy.data.objects[dst] if isinstance(dst, str) else dst
    sc = bpy.context.scene
    _set_action(src, action)
    f0, f1 = (int(round(v)) for v in action.frame_range)
    fk = _ClipFk(dst)
    a_rest = {b.name: b.matrix_local.to_3x3() for b in src.data.bones}
    hips0 = src.data.bones["hips"].head_local
    tips = {side: tip for side, (_, _, tip) in _clip_soles(src).items()}
    under = _clip_sole_points(dst)
    legs = {f"{s}{n}" for s in ("left", "right") for n in ("UpperLeg", "LowerLeg", "Foot", "Toes")}
    out = []
    for f in range(f0, f1 + 1):
        sc.frame_set(f)
        pose = {pb.name: pb.matrix.copy() for pb in src.pose.bones}
        way = lambda n: pose[n].to_3x3().normalized() @ a_rest[n].inverted()  # its turn from rest, in the armature's space
        fk.move = pose["hips"].translation - hips0
        fk.update()
        for n in fk.order:
            if n not in pose or n in legs:
                continue
            turn = way(n)
            if n == "chest" and "upperChest" not in fk.rest and "upperChest" in pose:
                turn = turn.to_quaternion().slerp(way("upperChest").to_quaternion(), 0.5).to_matrix()
            fk.turn(n, turn @ fk.rest_rot(n))
        fk.update()
        for side in ("left", "right"):
            foot, toes = f"{side}Foot", f"{side}Toes"
            ankle = pose[foot].translation.copy()
            if toes in pose and toes not in fk.rest:
                rest = src.data.bones[foot].head_local
                tip = Vector((rest.x, tips[side], 0.0))
                at = pose[toes].translation + way(toes) @ (tip - src.data.bones[toes].head_local)
                ankle += at - (ankle + way(foot) @ (tip - rest))
                # Its sole is its own: up, if a corner of it would go through the floor.
                turn = way(foot)
                low = min((turn @ (p - rest)).z for p in under[side]) if under[side] else 0.0
                ankle.z = max(ankle.z, -low)
            _clip_leg(fk, side, ankle, way(foot) @ fk.rest_rot(foot))
            if toes in fk.rest and toes in pose:
                fk.turn(toes, way(toes) @ fk.rest_rot(toes))
        out.append(({n: q.copy() for n, q in fk.q.items()}, fk.move.copy()))
    src.animation_data.action = None
    reset_pose(src)
    return _clip_write(dst, name or f"{action.name}__{dst.get('trino_tier', 'tier')}", out, sc.render.fps)


def stash_armature_clips(arm, actions):
    """{clip: action} as muted NLA tracks of `arm`, one glTF animation each, and
    the rest pose on screen: what `trino_export.export_glb` reads."""
    if isinstance(arm, str):
        arm = bpy.data.objects[arm]
    ad = arm.animation_data_create()
    ad.action = None
    for t in list(ad.nla_tracks):
        ad.nla_tracks.remove(t)
    for clip, act in actions.items():
        tr = ad.nla_tracks.new()
        tr.name = clip
        st = tr.strips.new(clip, int(round(act.frame_range[0])), act)
        st.name = clip
        if getattr(act, "slots", None):
            st.action_slot = act.slots[0]
        tr.mute = True
    reset_pose(arm)
    return list(actions)
