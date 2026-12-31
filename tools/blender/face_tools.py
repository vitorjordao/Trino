# Faces on body_tools' head (issue #397): the joints of a face, their weights,
# the poses of the expressions, brows, lashes and irises, and the consoles'
# small drawings. The engine's half is `trino_core::anim::face`.
#
# Load after body_tools, into the same namespace (see hair_tools.py):
#
#   head = ns["body"](t)
#   J = ns["face_joints"](t)                    # {name: {head, parent}}, about 21 beside the eyes
#   W = ns["face_weights"](head, t)             # vertices x joints; "head" keeps the rest
#   ns["face_bind"](head, t)                    # splits the vertex group "head" by them
#   P = ns["face_poses"](t)                     # {expression: {joint: (turn, move)}}
#   ns["face_pose"](head, t, {"joy": 1.0})      # a posed copy to look at, no armature
#   print(ns["lid_check"](head, t))             # 5 steps, from two views
#   ns["face_file"]("assets/art/x.face.ron", "models/x", t, cells=...)
#
# Lids turn around the eyeball's middle, so they stay on it. Turns are rotation
# vectors in degrees, moves are centimetres, both in Blender's axes here (the
# face looks toward -Y); `face_file` writes them in glTF's.
import bpy, math
import numpy as np
from mathutils import Vector
from mathutils.bvhtree import BVHTree

VOWELS = ("a", "i", "u", "e", "o")


def _smooth(x):
    x = np.clip(x, 0.0, 1.0)
    return x * x * (3 - 2 * x)


def _eye_at(t, s):
    front, e, R = _face_shape(t)[1], t["landmarks"]["eye_l"], t["eye_radius"]
    return np.array([e[0] * s, front(e[0] * s, e[2]) + R * 0.86, e[2]])


def face_joints(t):
    """The joints of the face: {name: {"head": rest position, "parent": name}}."""
    lm, hs, front = t["landmarks"], t["head_scale"], _face_shape(t)[1]
    m, br = lm["mouth"], lm["brow"]
    on = lambda x, z: [x, front(x, z), z]
    w = 0.0245 * hs
    J = {"face_jaw": {"head": [0.0, lm["ear_l"][1] - 0.010 * hs, lm["ear_l"][2] - 0.022 * hs], "parent": "head"},
         "face_lip_up": {"head": on(0, m[2] + 0.004 * hs), "parent": "head"},
         "face_lip_low": {"head": on(0, m[2] - 0.004 * hs), "parent": "face_jaw"}}
    for s, x in ((1, "l"), (-1, "r")):
        c = _eye_at(t, s)
        J[f"face_lid_up_{x}"] = {"head": c.tolist(), "parent": "head"}
        J[f"face_lid_low_{x}"] = {"head": c.tolist(), "parent": "head"}
        for n, k, dz in (("in", 0.42, 0.0), ("mid", 1.0, 0.003), ("out", 1.55, 0.0)):
            J[f"face_brow_{n}_{x}"] = {"head": on(lm["eye_l"][0] * k * s, br[2] + dz * hs), "parent": "head"}
        J[f"face_cheek_{x}"] = {"head": on(0.046 * hs * s, lm["nose_tip"][2] + 0.004 * hs), "parent": "head"}
        J[f"face_lip_corner_{x}"] = {"head": on(w * s, m[2]), "parent": "head"}
        J[f"face_lip_up_{x}"] = {"head": on(w * 0.5 * s, m[2] + 0.004 * hs), "parent": "head"}
        J[f"face_lip_low_{x}"] = {"head": on(w * 0.5 * s, m[2] - 0.004 * hs), "parent": "face_jaw"}
    return J


def _lid_angles(t):
    """The opening's edge above and below, and where the two lids meet, in radians."""
    op = t["eye_open"]
    return math.asin(0.585 * op / 1.085), -math.asin(0.565 * op / 1.085), math.radians(-9.0) * op


def face_weights_at(P, region, t):
    """(names, weights): one column per joint for points with region names."""
    J = face_joints(t)
    names = list(J)
    at = {n: i for i, n in enumerate(names)}
    W = np.zeros((len(P), len(names)))
    lm, hs, R, op = t["landmarks"], t["head_scale"], t["eye_radius"], t["eye_open"]
    region = np.asarray(region)
    mz, wm = lm["mouth"][2], 0.0245 * hs
    head_part = P[:, 2] > lm["neck_top"][2] - 0.02 * hs
    ear = np.char.startswith(region.astype(str), "ear")
    ball = np.char.startswith(region.astype(str), "eyeball")
    lid = np.char.startswith(region.astype(str), "lid") | np.char.startswith(region.astype(str), "socket") | np.char.startswith(region.astype(str), "lash")
    skin = head_part & ~ear & ~ball
    # The jaw: below a line from the mouth to its hinge, all of the lower lip, none of the upper.
    hinge = np.asarray(J["face_jaw"]["head"])
    fy = _face_shape(t)[1](0, mz)
    f = np.clip((P[:, 1] - fy) / (hinge[1] - fy), 0, 1.6)
    line = mz + (hinge[2] - mz) * f
    jaw = _smooth(0.5 + (line - P[:, 2]) / (0.016 * hs)) * _smooth((hinge[1] + 0.022 * hs - P[:, 1]) / (0.045 * hs))
    c = np.clip(np.abs(P[:, 0]) / wm, 0, 1.3)
    inner = np.isin(region.astype(str), ["lips", "mouth_bag"])
    split = np.where(P[:, 2] < mz, 1 - 0.5 * np.minimum(c, 1) ** 3, 0.5 * np.minimum(c, 1) ** 3)
    jaw = np.where(inner, split, jaw)
    jaw *= _smooth((P[:, 2] - (lm["neck_top"][2] - 0.005 * hs)) / (0.020 * hs)) if lm["neck_top"][2] < lm["chin"][2] else 1.0
    jaw = np.where(skin, jaw, 0)
    g = lambda n, rx, rz, ry=0.03: np.exp(-(((P - np.asarray(J[n]["head"])) / (np.array([rx, ry, rz]) * hs)) ** 2).sum(1)) * skin
    lower = P[:, 2] < mz
    for x in ("l", "r"):
        W[:, at[f"face_lip_corner_{x}"]] = 0.85 * g(f"face_lip_corner_{x}", 0.0095, 0.011)
        W[:, at[f"face_cheek_{x}"]] = 0.70 * g(f"face_cheek_{x}", 0.017, 0.015)
        W[:, at[f"face_lip_up_{x}"]] = 0.80 * g(f"face_lip_up_{x}", 0.0085, 0.0085) * ~lower
        W[:, at[f"face_lip_low_{x}"]] = 0.80 * g(f"face_lip_low_{x}", 0.0085, 0.0085) * lower
        for n in ("in", "mid", "out"):
            W[:, at[f"face_brow_{n}_{x}"]] = 0.92 * g(f"face_brow_{n}_{x}", 0.014, 0.0115) * ~lid
    W[:, at["face_lip_up"]] = 0.85 * g("face_lip_up", 0.0080, 0.0085) * ~lower
    W[:, at["face_lip_low"]] = 0.85 * g("face_lip_low", 0.0080, 0.0085) * lower
    over = np.maximum(1.0, W.sum(1, keepdims=True))
    W /= over
    # What a lip or a cheek leaves of a point, the jaw and the head share.
    W[:, at["face_jaw"]] = jaw * (1 - W.sum(1))
    # The lids: a point turns as far as it must to reach the line where they meet.
    up, low, meet = _lid_angles(t)
    for s, x in ((1, "l"), (-1, "r")):
        c = _eye_at(t, s)
        d = P - c
        mine = lid & (np.sign(P[:, 0]) == s)
        rho = np.hypot(d[:, 0] / (0.94 * R), d[:, 2] / (0.585 * R * op))
        reach = np.hypot(d[:, 0] / (1.36 * R), d[:, 2] / (1.10 * R))
        k = np.where((d[:, 1] > -0.25 * R) & (np.hypot(d[:, 0], d[:, 2]) < 1.05 * R), 1.0, 1 - _smooth((reach - 0.62) / 0.40))
        phi = np.arctan2(d[:, 2], np.maximum(-d[:, 1], 1e-6))
        edge = _smooth((1.02 - np.abs(d[:, 0]) / R) / 0.03)  # the line itself goes a hair past, but at its ends
        wu = np.clip((phi - meet + 0.05 * edge) / (up - meet), 0, 1.1) * k
        wl = np.clip((meet - phi + 0.03 * edge) / (meet - low), 0, 1.1) * k
        W[mine] = 0
        W[:, at[f"face_lid_up_{x}"]] = np.where(mine & (phi >= meet), wu, 0)
        W[:, at[f"face_lid_low_{x}"]] = np.where(mine & (phi < meet), wl, 0)
    keep = np.argsort(-W, axis=1)[:, 3:]  # three beside "head": the engine takes four
    np.put_along_axis(W, keep, 0, axis=1)
    W[W < 0.01] = 0
    return names, W


def _face_regions(obj):
    """A region name for each vertex; the small parts of a face win over skin."""
    _, faces, reg, _ = _read(obj)
    out = [""] * len(obj.data.vertices)
    rank = lambda r: 2 if r.startswith(("lips", "lid", "eyeball", "mouth_bag", "lash")) else 1 if r.startswith(("socket", "mouth_ring", "ear")) else 0
    for f, r in zip(faces, reg):
        for i in f:
            if not out[i] or rank(r) > rank(out[i]):
                out[i] = r
    return out


def face_weights(obj, t):
    co, _, _, _ = _read(obj)
    return face_weights_at(co, _face_regions(obj), t)


def face_bind(obj, t):
    """Gives the face's joints their share of the vertex group `head`."""
    names, W = face_weights(obj, t)
    hg = obj.vertex_groups.get("head") or obj.vertex_groups.new(name="head")
    base = np.zeros(len(obj.data.vertices))
    for v in obj.data.vertices:
        for g in v.groups:
            if g.group == hg.index:
                base[v.index] = g.weight
    for j, n in enumerate(names):
        vg = obj.vertex_groups.get(n) or obj.vertex_groups.new(name=n)
        for i in np.nonzero(W[:, j] * base)[0]:
            vg.add([int(i)], float(W[i, j] * base[i]), 'REPLACE')
    left = base * (1 - W.sum(1))
    for i in np.nonzero(base)[0]:
        hg.add([int(i)], float(left[i]), 'REPLACE')
    return names


def face_poses(t):
    """Every expression: {joint: (turn in degrees, move in centimetres)}."""
    k = t["head_scale"]
    up, low, meet = _lid_angles(t)
    du, dl = math.degrees(up - meet), math.degrees(meet - low)
    Z = (0.0, 0.0, 0.0)
    both = lambda n, turn=Z, move=Z: {f"{n}_l": (turn, move), f"{n}_r": ((turn[0], -turn[1], -turn[2]), (-move[0], move[1], move[2]))}
    lid = lambda x, a, b=0.0: {f"face_lid_up_{x}": ((du * a, 0, 0), (0, -0.06 * k * max(a, 0), 0)), f"face_lid_low_{x}": ((-dl * b, 0, 0), (0, -0.05 * k * b, 0))}
    lids = lambda a, b=0.0: {**lid("l", a, b), **lid("r", a, b)}
    jaw = lambda deg: {"face_jaw": ((deg, 0, 0), Z)}
    move = lambda *v: tuple(c * k for c in v)
    P = {
        "blink_l": lid("l", 1.0, 1.0),
        "blink_r": lid("r", 1.0, 1.0),
        "brow_up": {**both("face_brow_in", move=move(0, 0, .55)), **both("face_brow_mid", move=move(0, 0, .75)), **both("face_brow_out", move=move(0, 0, .5))},
        "brow_down": {**both("face_brow_in", move=move(-.10, -.10, -.55)), **both("face_brow_mid", move=move(-.10, 0, -.40)), **both("face_brow_out", move=move(0, 0, -.1))},
        "joy": {**both("face_lip_corner", move=move(.55, .25, .75)), **both("face_cheek", move=move(.10, -.22, .55)), **lids(.22, .75),
                **both("face_lip_up", move=move(.12, .05, .22)), "face_lip_up": (Z, move(0, .05, .05)), **both("face_lip_low", move=move(.12, .05, .16)),
                **both("face_brow_mid", move=move(0, 0, .25)), **both("face_brow_out", move=move(0, 0, .10)), **jaw(3.0)},
        "anger": {**both("face_brow_in", move=move(-.28, -.18, -.95)), **both("face_brow_mid", move=move(-.18, -.05, -.45)), **both("face_brow_out", move=move(0, 0, .35)),
                  **lids(.18, .35), **both("face_lip_corner", move=move(-.10, 0, -.50)), "face_lip_up": (Z, move(0, -.05, .10)),
                  **both("face_lip_up", move=move(0, 0, .16)), "face_lip_low": (Z, move(0, -.05, .14))},
        "sorrow": {**both("face_brow_in", move=move(-.10, 0, .85)), **both("face_brow_mid", move=move(0, 0, .15)), **both("face_brow_out", move=move(0, 0, -.45)),
                   **lids(.36, .10), **both("face_lip_corner", move=move(-.05, .05, -.65)), "face_lip_low": (Z, move(0, -.08, .18)), **both("face_cheek", move=move(0, 0, -.15))},
        "surprise": {**both("face_brow_in", move=move(0, 0, .85)), **both("face_brow_mid", move=move(0, 0, 1.0)), **both("face_brow_out", move=move(0, 0, .75)),
                     **lids(-.28, -.25), **jaw(15.0), **both("face_lip_corner", move=move(-.45, -.05, -.35))},
        "a": {**jaw(15.0), **both("face_lip_corner", move=move(-.05, 0, -.40))},
        "i": {**jaw(3.5), **both("face_lip_corner", move=move(.45, .15, .05)), "face_lip_up": (Z, move(0, 0, .12)), **both("face_lip_up", move=move(.12, 0, .14))},
        "u": {**jaw(4.0), **both("face_lip_corner", move=move(-.85, -.35, 0)), "face_lip_up": (Z, move(0, -.45, .05)), "face_lip_low": (Z, move(0, -.45, 0)),
              **both("face_lip_up", move=move(-.30, -.40, 0)), **both("face_lip_low", move=move(-.30, -.40, 0))},
        "e": {**jaw(8.0), **both("face_lip_corner", move=move(.28, .10, -.12)), **both("face_lip_up", move=move(.06, 0, .06))},
        "o": {**jaw(12.0), **both("face_lip_corner", move=move(-.75, -.30, -.30)), "face_lip_up": (Z, move(0, -.30, .05)), "face_lip_low": (Z, move(0, -.30, .05)),
              **both("face_lip_up", move=move(-.22, -.28, 0)), **both("face_lip_low", move=move(-.22, -.28, 0))},
    }
    return P


def _turn(v):
    v = np.radians(np.asarray(v, float))
    a = np.linalg.norm(v)
    if a < 1e-9:
        return np.eye(3)
    x, y, z = v / a
    K = np.array([[0, -z, y], [z, 0, -x], [-y, x, 0]])
    return np.eye(3) + math.sin(a) * K + (1 - math.cos(a)) * K @ K


def face_matrices(t, weights, look=(0.0, 0.0), poses=None):
    """{joint: 3x4 about the model} for a mix of expressions and a gaze (yaw to
    the left, pitch up, degrees). The engine does the same sums."""
    J, P = face_joints(t), poses or face_poses(t)
    sums = {}
    for e, w in weights.items():
        for n, (turn, move) in P[e].items():
            a = sums.setdefault(n, [np.zeros(3), np.zeros(3)])
            a[0] += np.asarray(turn, float) * w
            a[1] += np.asarray(move, float) * w * 0.01
    up, low, meet = _lid_angles(t)
    for x in ("l", "r"):  # nothing closes a lid past closed
        for n, full in ((f"face_lid_up_{x}", math.degrees(up - meet)), (f"face_lid_low_{x}", -math.degrees(meet - low))):
            if n in sums:
                r = sums[n][0][0] / full
                if r > 1:
                    sums[n][0] /= r
                    sums[n][1] /= r
            if abs(look[1]) > 0:
                a = sums.setdefault(n, [np.zeros(3), np.zeros(3)])
                closed = min(1.0, max(0.0, a[0][0] / full))
                a[0][0] += -look[1] * 0.35 * (1 - closed)
    M = {}

    def of(n):
        if n not in J:
            return np.eye(3), np.zeros(3)
        if n not in M:
            pr, pt = of(J[n]["parent"])
            turn, move = sums.get(n, (np.zeros(3), np.zeros(3)))
            c, r = np.asarray(J[n]["head"]), _turn(turn)
            M[n] = (pr @ r, pr @ (c - r @ c + move) + pt)
        return M[n]

    for n in J:
        of(n)
    for s, n in ((1, "leftEye"), (-1, "rightEye")):
        c, r = _eye_at(t, s), _turn((0, 0, look[0])) @ _turn((-look[1], 0, 0))
        M[n] = (r, c - r @ c)
    return M


def _posed(co, region, t, M):
    names, W = face_weights_at(co, region, t)
    out = co * (1 - W.sum(1, keepdims=True))
    for j, n in enumerate(names):
        r, m = M[n]
        out += W[:, j:j + 1] * (co @ r.T + m)
    region = np.asarray(region).astype(str)
    for x, n in (("l", "leftEye"), ("r", "rightEye")):
        mine = np.isin(region, [f"{p}_{x}" for p in ("eyeball", "iris", "pupil", "eye_light")])
        out[mine] = co[mine] @ M[n][0].T + M[n][1]
    return out


def face_pose(obj, t, weights, look=(0.0, 0.0), name=None):
    """A copy of a mesh with the expression in it, to look at."""
    co, _, _, _ = _read(obj)
    new = obj.copy()
    new.data = obj.data.copy()
    new.name = name or f"{obj.name}_posed"
    bpy.context.scene.collection.objects.link(new)
    out = _posed(co, _face_regions(obj), t, face_matrices(t, weights, look))
    new.data.vertices.foreach_set("co", out.ravel())
    new.data.update()
    return new


def lid_check(obj, t, steps=5):
    """Closes both lids in steps. Finds a lid inside the eyeball and, closed, an
    eye still seen from the front and from the side and above."""
    co, faces, reg, _ = _read(obj)
    rv = _face_regions(obj)
    R = t["eye_radius"]
    findings, deepest, seen = [], 9.0, 0
    lids = [(f, r) for f, r in zip(faces, reg) if r.startswith("lid")]
    for k in range(steps):
        w = k / (steps - 1)
        P = _posed(co, rv, t, face_matrices(t, {"blink_l": w, "blink_r": w}))
        for f, r in lids:
            c = _eye_at(t, 1 if r.endswith("l") else -1)
            Q = P[list(f)]
            pts = np.concatenate([Q, 0.5 * (Q + np.roll(Q, 1, 0)), Q.mean(0, keepdims=True)])
            if (co[list(f)][:, 1] > c[1] - 0.45 * R).any():
                continue  # the inside, behind the edge
            d = (np.linalg.norm(pts - c, axis=1).min() - R) * 100
            if d < deepest:
                deepest, where = d, w
        if k == steps - 1:
            tree = BVHTree.FromPolygons([Vector(p) for p in P], faces)
            for s in (1, -1):
                c = _eye_at(t, s)
                for yaw, pitch in ((0, 0), (35, 15), (-35, 15), (0, -25)):
                    a, b = math.radians(yaw), math.radians(pitch)
                    v = np.array([math.sin(a) * math.cos(b), -math.cos(a) * math.cos(b), math.sin(b)])
                    u = np.array([math.cos(a), math.sin(a), 0])
                    n = np.cross(v, u)
                    for i in np.linspace(-1, 1, 25):
                        for j in np.linspace(-0.9, 0.9, 21):
                            o = c + v * R * 4 + u * i * R - n * j * R
                            hit = tree.ray_cast(Vector(o), Vector(-v))
                            seen += hit[2] is not None and reg[hit[2]].startswith("eyeball")
    if deepest < -0.02 * R * 100:  # the ball has flat faces, a hair inside its radius
        findings.append(f"the lid is {-deepest * 10:.1f} mm inside the eye when it is {where:.0%} closed")
    if seen:
        findings.append(f"{seen} of 4200 rays still see the eye when it is closed")
    return {"ok": not findings, "findings": findings, "numbers": {"nearest_mm": round(float(deepest) * 10, 2), "rays_that_see_the_eye": int(seen)}}


# ---- brows, lashes, irises --------------------------------------------------
def eyebrows(t, thick=1.0, arch=1.0, name="eyebrows"):
    """Two strips that lie on the brow and move with its three joints."""
    lm, hs, front = t["landmarks"], t["head_scale"], _face_shape(t)[1]
    e, z0 = lm["eye_l"][0], lm["brow"][2]
    q = Quads()
    for s, x in ((1, "l"), (-1, "r")):
        rows = []
        for u in np.linspace(0, 1, 7):
            px = e * (0.42 + 1.18 * u)
            z = z0 + hs * arch * (0.0045 * math.sin(math.pi * min(1.0, u * 0.80 + 0.08)) - 0.0020 * u)
            h = hs * thick * 0.0036 * (1 - 0.72 * max(0.0, (u - 0.35) / 0.65)) * (0.75 + 0.25 * min(1.0, u * 6))
            ring = [(px * s, front(px, z + dz) + dy * hs, z + dz) for dz, dy in ((-h, 0.0008), (-h * 0.8, -0.0014), (h * 0.8, -0.0014), (h, 0.0008))]
            rows.append(q.add(ring))
        for a, b in zip(rows, rows[1:]):
            q.bridge(a, b, f"eyebrow_{x}")
        q.face(rows[0], f"eyebrow_{x}")
        q.face(rows[-1][::-1], f"eyebrow_{x}")
    return q.object(name)


def lashes(t, length=1.0, name="lashes"):
    """The dark line of the upper lid, a wedge that goes with it."""
    hs, R, op = t["head_scale"], t["eye_radius"], t["eye_open"]
    q = Quads()
    for s, x in ((1, "l"), (-1, "r")):
        c = _eye_at(t, s)
        rows = []
        for u in np.linspace(0.02, 0.98, 9):
            a = math.pi * (1 - u) if s > 0 else math.pi * u
            dx = 0.95 * R * math.cos(a)
            dz = 0.585 * R * op * math.sin(a) + (0.0011 * s * math.cos(a) + 0.0012 * math.sin(a)) * hs
            y = -math.sqrt(max((1.085 * R) ** 2 - dx * dx - dz * dz, (R * 0.25) ** 2))
            p = c + [dx, y, dz]
            n = _unit(p - c)
            w = hs * length * (0.0010 + 0.0018 * u) * (0.4 + 0.6 * math.sin(math.pi * min(1, 0.15 + u)) ** 0.5)
            rows.append(q.add([p + n * 0.0002 * hs, p + n * w + np.array([0.6 * s * w * u, -0.0016 * hs * (1 - u), 0.7 * w]), p + n * 0.0003 * hs + np.array([0, -0.0016 * hs * (1 - u), w * 1.1])]))
        for a, b in zip(rows, rows[1:]):
            q.bridge(a, b, f"lash_{x}")
        for r in (rows[0], rows[-1][::-1]):
            q.f.append(tuple(r))
            q.r.append(q.region(f"lash_{x}"))
    return q.object(name)


def irises(t, size=0.56, pupil=0.45, light=True, name="irises"):
    """Iris, pupil and a light on each eyeball; regions iris_, pupil_, eye_light_."""
    R = t["eye_radius"]
    q = Quads()
    for s, x in ((1, "l"), (-1, "r")):
        c = _eye_at(t, s)

        def disc(mx, mz, r, lift, nm, n=12):
            rim = [(mx + r * math.cos(2 * math.pi * (k + .5) / n), mz + r * math.sin(2 * math.pi * (k + .5) / n)) for k in range(n)]
            pts = [c + np.array([a, -math.sqrt(max(1e-9, 1 - a * a - b * b)), b]) * R * lift for a, b in rim]
            loop = q.add(pts)
            q.cap(loop, n // 4, nm, lambda p, k: c + _unit(p - c) * R * lift)
        disc(0, 0, size, 1.030, f"iris_{x}")
        disc(0, 0, size * pupil, 1.042, f"pupil_{x}", 8)
        if light:
            disc(0.17, 0.20, size * 0.20, 1.054, f"eye_light_{x}", 8)
    return q.object(name)


# ---- the consoles' drawings -------------------------------------------------
def face_plates(t, tier="low", head=None, lift=None):
    """Two small patches just in front of the face, eyes and mouth, with UVs: on
    the 3DS and the N64 they carry the drawing the strongest expression picks.
    When `head` is given, each vertex and quad center is raycast onto that mesh
    so the plate clears the real low-poly surface by at least `lift`."""
    lm, hs, front = t["landmarks"], t["head_scale"], _face_shape(t)[1]
    nx = 6 if tier == "low" else 4
    tree = BVHTree.FromObject(head, bpy.context.evaluated_depsgraph_get()) if head is not None else None
    gap = (0.0040 if tier == "low" else 0.0055) * hs if lift is None else lift * hs
    out = []
    for nm, cx, cz, w, h, nz in (("face_eyes", 0.0, lm["eye_l"][2] + 0.006 * hs, 0.068 * hs, 0.034 * hs, 2), ("face_mouth", 0.0, lm["mouth"][2], 0.034 * hs, 0.019 * hs, 1)):
        q = Quads()
        xs, zs = np.linspace(-w, w, nx + 1), np.linspace(-h, h, nz + 1)

        def surf_y(x, z):
            if tree is not None:
                hit = tree.ray_cast(Vector((x, -1.0, z)), Vector((0.0, 1.0, 0.0)))[0]
                if hit is not None:
                    return hit.y - gap
            return min(front(x, z), front(x * 0.96, z)) - (0.0030 * hs if head is None else gap)

        grid = [q.add([(x, surf_y(x, cz + z), cz + z) for x in xs]) for z in zs]
        for a, b in zip(grid, grid[1:]):
            for i in range(nx):
                q.face((a[i], a[i + 1], b[i + 1], b[i]), nm)
        if tree is not None:
            # Push quad corners out when an edge midpoint or face center comes closer than `gap`.
            verts = [list(v) for v in q.v]
            for _ in range(4):
                moved = False
                for f in q.f:
                    samples = [(f, np.mean([verts[k] for k in f], axis=0))]
                    for k in range(len(f)):
                        i0, i1 = f[k], f[(k + 1) % len(f)]
                        samples.append(((i0, i1), 0.5 * (np.asarray(verts[i0]) + np.asarray(verts[i1]))))
                    for idxs, p in samples:
                        hit = tree.ray_cast(Vector((float(p[0]), -1.0, float(p[2]))), Vector((0.0, 1.0, 0.0)))[0]
                        if hit is not None:
                            need = gap - (hit.y - float(p[1]))
                            if need > 1e-4:
                                for idx in idxs:
                                    verts[idx][1] -= need + 0.0002
                                moved = True
                if not moved:
                    break
            q.v = [tuple(v) for v in verts]
        o = q.object(nm, first=len(q.f))
        uv = o.data.uv_layers.new(name="UVMap").data
        for p in o.data.polygons:
            for li, vi in zip(p.loop_indices, p.vertices):
                v = o.data.vertices[vi].co
                uv[li].uv = ((v.x - cx + w) / (2 * w), (v.z - cz + h) / (2 * h))
        out.append(o)
    return out


def face_cells(palette, size=(64, 32), mouth_size=(32, 16), over=8, eye_aspect=None, mouth_aspect=None):
    """The drawings: {"eyes": {name: RGBA array}, "mouth": {...}}, top row first,
    from a few numbers per expression. palette: skin, line, white, iris, pupil,
    brow, lip, inside (0..1 sRGB)."""
    # eyes: open above, open below, brow height, brow tilt (+ = inner end down), look, happy arc
    eyes = {"neutral": (1, 1, 0, 0, 0, 0), "blink": (.05, .05, -.02, 0, 0, 0), "joy": (0, 0, .06, 0, 0, 1), "anger": (.60, .9, -.10, .68, 0, 0),
            "sorrow": (.62, .95, .06, -.58, 0, 0), "surprise": (1.22, 1.15, .16, 0, 0, 0), "look_l": (1, 1, 0, 0, 1, 0), "look_r": (1, 1, 0, 0, -1, 0)}
    # mouth: half width, open, curve (+ = corners up)
    mouth = {"neutral": (.46, .03, .06), "joy": (.68, .44, .46), "anger": (.52, .05, -.38), "sorrow": (.46, .05, -.42), "surprise": (.32, .72, 0),
             "a": (.56, .76, .02), "i": (.72, .28, .12), "u": (.26, .34, 0), "e": (.62, .48, .06), "o": (.38, .70, 0)}

    def canvas(wh, aspect):
        w, h = wh[0] * over, wh[1] * over
        x, y = np.meshgrid((np.arange(w) + .5) / w * 2 - 1, 1 - (np.arange(h) + .5) / h * 2)
        return x * (wh[0] / wh[1] if aspect is None else aspect), y, np.zeros((h, w, 4))

    def put(img, mask, color):
        img[mask] = (*color, 1.0)

    def done(img):
        h, w = img.shape[0] // over, img.shape[1] // over
        b = img.reshape(h, over, w, over, 4)
        a = b[..., 3].mean((1, 3))
        rgb = (b[..., :3] * b[..., 3:]).sum((1, 3)) / np.maximum(b[..., 3].sum((1, 3)), 1e-9)[..., None]
        return np.dstack([rgb, (a >= 0.5).astype(float)])

    out = {"eyes": {}, "mouth": {}}
    for n, (hi, lo, bh, tilt, look, arc) in eyes.items():
        x, y, img = canvas(size, eye_aspect)
        for s in (-1, 1):
            u, v = (x - 1.10 * s) / 0.56, (y + 0.22) / 0.56
            edge = np.clip(1 - u ** 2, 0, None) ** 0.5
            if arc:
                line = np.abs(v - (0.42 * edge - 0.10)) < 0.15
                put(img, line & (np.abs(u) < 0.98), palette["line"])
            else:
                if hi > 0.3:
                    outline = (np.abs(u) < 1.02) & (v < hi * 1.0 * edge + 0.18) & (v > -lo * 0.80 * edge - 0.04)
                else:
                    outline = (np.abs(u) < 1.02) & (np.abs(v + 0.02 - 0.06 * edge) < 0.14)
                put(img, outline, palette["line"])
                inside = (np.abs(u) < 0.98) & (v < hi * 0.92 * edge) & (v > -lo * 0.80 * edge) & (hi > 0.3)
                put(img, inside, palette["white"])
                iu, iv = (u - 0.42 * look) / 0.56, (v - 0.05) / 0.80
                put(img, inside & (iu ** 2 + iv ** 2 < 1), palette["iris"])
                put(img, inside & ((iu / .52) ** 2 + (iv / .55) ** 2 < 1), palette["pupil"])
                put(img, inside & (((iu + .32) / .30) ** 2 + ((iv - .42) / .28) ** 2 < 1), palette["white"])
            bu = (x - 1.10 * s) / 0.66
            by = 0.66 + bh + tilt * 0.26 * bu * s - 0.10 * bu ** 2
            put(img, (np.abs(bu) < 1) & (np.abs(y - by) < 0.095), palette["brow"])
        out["eyes"][n] = done(img)
    for n, (hw, op, curve) in mouth.items():
        x, y, img = canvas(mouth_size, mouth_aspect)
        u = x / (hw * 2)
        edge = np.clip(1 - u ** 2, 0, None) ** 0.5
        mid = curve * (u ** 2 - 0.5) * 1.4
        top, bottom = mid + op * 0.35 * edge, mid - op * 1.05 * edge
        lip = 0.14
        put(img, (np.abs(u) < 1.06) & (y < top + lip) & (y > bottom - lip), palette["lip"])
        if op > 0.1:
            put(img, (np.abs(u) < 0.97) & (y < top) & (y > bottom), palette["inside"])
            if n in ("joy", "a", "i", "e"):
                teeth = min(0.32, op * 0.82) if n == "i" else min(0.24, op * 0.45)
                put(img, (np.abs(u) < 0.88) & (y < top) & (y > top - teeth) & (y > bottom), palette["white"])
        else:
            put(img, (np.abs(u) < 1.0) & (np.abs(y - mid) < 0.095), palette["line"])
        out["mouth"][n] = done(img)
    return out


# ---- the file ---------------------------------------------------------------
def face_file(path, model, t, cells=None, life=True, distance=14.0, note=""):
    """Writes `assets/art/<name>.face.ron`. `cells`: {"eyes": {expression: sprite}, "mouth": {...}}."""
    n3 = lambda v: "(" + ", ".join(f"{round(float(c), 3) + 0.0:g}" for c in v) + ")"
    gl = lambda v: (v[0], v[2], -v[1])  # Blender's axes to glTF's
    out = [f"// Written by {note or 'tools/blender/face_tools.py'}: edit the script, not this file.", "(", f'    model: "{model}",', "    poses: {"]
    for e, js in face_poses(t).items():
        out.append(f'        "{e}": {{')
        for j, (turn, move) in js.items():
            parts = [f"{k}: {n3(gl(v))}" for k, v in (("turn", turn), ("move", move)) if any(abs(c) > 1e-6 for c in v)]
            if parts:
                out.append(f'            "{j}": ({", ".join(parts)}),')
        out.append("        },")
    out += ["    },", '    gaze: (left: "leftEye", right: "rightEye", yaw: 28, pitch: 20, lids: 0.35, lid_up: ["face_lid_up_l", "face_lid_up_r"]),']
    for k, d in (cells or {}).items():
        out.append(f"    {k}: {{ " + ", ".join(f'"{e}": "{s}"' for e, s in d.items()) + " },")
    if life:
        out.append("    life: (blink: (2.0, 6.0), close: 0.07, open: 0.11, glance: (0.8, 3.0), glance_deg: 3.0),")
    out += [f"    distance: {distance:g},", ")", ""]
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write("\n".join(out))
