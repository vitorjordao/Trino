# The lamplighter, the reference character of the model art epic (issue #387):
# one person made with every tool of the epic, for every target, from this
# script alone.
#
#   cargo xtask blender lamplighter            (the models, the textures, the face file)
#   cargo xtask blender lamplighter --sheet    (art/lamplighter/sheet.png)
#   cargo xtask blender lamplighter --shots    (docs/art/lamplighter: every picture of the table)
#
# The drawing is art/lamplighter/sheet.png and its landmarks: the body takes its
# proportions from them (`proportions_from`), the coat, the strap and the hair
# their lines. A part is remade by changing its function here.
import bpy, json, math, os, sys
import numpy as np

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
NS = globals()
for _f in ("body_tools", "rig_tools", "humanoid_clips", "hair_tools", "cloth_tools", "face_tools", "trino_export"):
    exec(open(os.path.join(ROOT, "tools", "blender", _f + ".py"), encoding="utf-8").read(), NS)

# The sheet's colors, sRGB.
SKIN, SKIN_D, BLUSH = (222, 168, 132), (190, 126, 98), (232, 150, 122)
HAIR, HAIR_D = (158, 74, 44), (118, 50, 34)
COAT, COAT_D, LINING = (52, 82, 100), (36, 58, 76), (30, 46, 60)
AMBER, AMBER_D = (222, 152, 62), (178, 112, 44)
SHIRT, TROUSERS = (232, 220, 192), (92, 74, 66)
BOOT, BOOT_D = (58, 46, 44), (40, 32, 32)
STRAP, BRASS = (138, 88, 52), (226, 186, 88)
WHITE, IRIS, INK = (246, 242, 234), (70, 112, 96), (38, 28, 34)
LIP, MOUTH = (204, 138, 110), (92, 34, 36)

HAIR_STYLE = {
    "line": 24.0,
    "back": {"roots": [(112, 248, 22, 7), (104, 256, 66, 7)], "len": 0.50, "flow": "down", "width": 0.27, "hang": 0.7, "lift": 0.024},
    "sides": {"roots": [(60, 112, 36, 4), (-112, -60, 36, 4), (48, 108, 68, 3), (-108, -48, 68, 3)], "len": 0.42, "flow": "down", "width": 0.22,
              "hang": 0.8, "lift": 0.018},
    "fringe": {"roots": [(-50, 54, 54, 7), (-62, 66, 76, 5)], "len": 0.36, "flow": "down", "sweep": 0.35, "width": 0.23, "hang": 0.7, "lift": 0.030},
    # The two loose locks of the brief: they are what the springs move.
    "loose": [{"root": (8, 82), "through": [(0.10, 0.36, 0.45), (0.21, 0.47, 0.31), (0.26, 0.46, 0.13)], "width": 0.13},
              {"root": (-150, 30), "through": [(-0.27, -0.44, 0.02), (-0.30, -0.47, -0.16), (-0.25, -0.48, -0.33)], "width": 0.13}],
}


def srgb(c):
    c = np.asarray(c, float) / 255
    return np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4)


def table(eyes=1.36):
    """The proportions of the sheet, with the drawing's larger eyes."""
    lm = json.load(open(os.path.join(ROOT, "art", "lamplighter", "sheet.json"), encoding="utf-8"))["landmarks"]
    keep = ("skull_top", "chin", "neck", "shoulder_l", "elbow_l", "wrist_l", "waist", "knee_l")
    t = proportions_from({k: lm[k] for k in keep})
    t["eye_radius"] *= eyes
    t["eye_open"], t["lips"] = 0.98, 0.46
    for r in t["head"]:  # a narrower jaw
        r[1] *= 1 - 0.13 * max(0.0, 1 - r[0] / 0.40)
    return t


def color(o, rule):
    """Vertex colors by face corner: rule(region, center, normal) -> sRGB."""
    co, faces, reg, _ = _read(o)
    at = o.data.color_attributes.get("Col") or o.data.color_attributes.new("Col", 'FLOAT_COLOR', 'CORNER')
    o.data.color_attributes.active_color = at
    for p, r in zip(o.data.polygons, reg):
        c = (*srgb(rule(r, co[list(p.vertices)].mean(0), np.array(p.normal))), 1.0)
        for li in p.loop_indices:
            at.data[li].color = c
    return o


def _strap_path(t):
    """Over the right shoulder, across the chest to the left hip and up the back."""
    path = [(68, 1.010), (45, 1.065), (18, 1.150), (-6, 1.235), (-26, 1.310), (-44, 1.375), (-62, 1.415), (-88, 1.445),
            (-114, 1.415), (-138, 1.365), (-164, 1.290), (-192, 1.195), (-220, 1.090), (-248, 1.010)]
    A, Z = np.radians([a for a, _ in path]), np.array([z for _, z in path])
    k, u = np.linspace(0, 1, len(A)), np.linspace(0, 1, 38)
    a, z = np.interp(u, k, A), np.interp(u, k, Z)
    rx = np.interp(z, [0.9, 1.07, 1.25, 1.40, 1.45], [0.25, 0.20, 0.23, 0.20, 0.13])
    P = [(math.sin(x) * r, -math.cos(x) * r * 0.75, h) for x, r, h in zip(a, rx, z)]
    return [(0.224, -0.030, 0.990)] + P + [(0.224, 0.074, 0.990)]  # both ends go into the pouch


def bag(t):
    """The lamp pouch on the left hip: a rounded box, a flap and its clasp."""
    q = Quads()
    c, n = np.array([0.222, 0.022]), 12
    rows = [(0.872, 0.020, 0.042), (0.880, 0.029, 0.052), (0.915, 0.034, 0.057), (0.955, 0.034, 0.058), (0.957, 0.038, 0.062), (0.995, 0.034, 0.058), (1.012, 0.022, 0.046)]
    rings = []
    for z, rx, ry in rows:
        ring = []
        for i in range(n):
            a = 2 * math.pi * (i + 0.5) / n
            ring.append((c[0] + (z - 0.94) * 0.10 + rx * _power(math.cos(a), 3.0), c[1] + ry * _power(math.sin(a), 3.0), z))
        rings.append(q.add(ring))
    for k, (a, b) in enumerate(zip(rings, rings[1:])):
        q.bridge(a, b, "flap" if k >= 3 else "bag")
    q.cap(rings[0], 3, "bag")
    q.cap(rings[-1], 3, "flap")
    o = q.object("bag")
    b = button([c[0] + 0.0385, c[1], 0.965], [1, 0, 0.1], radius=0.011, thick=0.005, name="clasp")
    return [o, b]


def geometry(tier="full", t=None):
    """Every piece in the rest pose, colored, before any weight: {name: object}."""
    t = t or table()
    full = tier == "full"
    P = {}
    P["body"] = body(t, tier)
    P["shirt"] = garment(P["body"], ["waist", "chest", "shoulder", "neck_low"], 0.004, name="shirt")
    P["trousers"] = garment(P["body"], ["pelvis", "crotch", "thigh", "knee", "shin"], 0.007, name="trousers", cut=lambda p: p[:, 2].max() < 0.34)
    top = 0.385
    P["boots"] = garment(P["body"], ["shin", "ankle", "heel", "foot", "ball", "toes"], lambda p: 0.012 + 0.012 * min(1.0, max(0.0, (p[2] - 0.12) / 0.25)),
                         name="boots", cut=lambda p: p[:, 2].min() > top)
    P["coat"] = coat(P["body"], t, length=0.60, collar=0.042, open_front=2, flare=0.10, folds=6, depth=0.017, seed=3)
    P["cuffs"] = garment(P["body"], ["upper_arm", "elbow"], 0.026, thick=0.012, name="cuffs", cut=_not_cuff(t))
    P["scarf"] = scarf(P["body"], t)
    P["hair"] = hair(P["body"], t, HAIR_STYLE, tier)
    P["trim_l"] = trim(P["coat"], "front_l", 0.013, name="trim")
    P["trim_r"] = trim(P["coat"], "front_r", 0.013, name="trim")
    P["belt"] = strap([(math.sin(a) * 0.2, -math.cos(a) * 0.2, t["landmarks"]["waist"][2] - 0.030) for a in np.linspace(-0.42, 0.42, 7)],
                      [P["shirt"], P["trousers"]], width=0.036, thick=0.004, lift=0.002, name="belt", closed=False)
    P["strap"] = strap(_strap_path(t), [P["coat"], P["shirt"]], width=0.040, thick=0.006, lift=0.003, name="strap", taut=60, closed=False)
    P["bag"], P["clasp"] = bag(t)
    front = json.loads(P["coat"]["trino_lines"])["front_l"]
    co, _, _, nrm = _read(P["coat"])
    line = co[front]
    for i, z in enumerate((1.320, 1.225, 1.130)):
        p = np.array([np.interp(z, line[::-1, 2], line[::-1, a]) for a in range(3)])
        tree = BVHTree.FromObject(P["coat"], bpy.context.evaluated_depsgraph_get())
        c, n, _, _ = tree.find_nearest(Vector(p + [0.026, 0, 0]))
        P[f"button_{i + 1}"] = button(c, n, 0.0105, 0.006, 8 if full else 6)
    c, n, _, _ = BVHTree.FromObject(P["belt"], bpy.context.evaluated_depsgraph_get()).find_nearest(Vector((0, -0.3, t["landmarks"]["waist"][2] - 0.030)))
    P["buckle"] = button(c, n, 0.022, 0.004, 4)
    if full:
        P["brows"], P["lashes"], P["irises"] = eyebrows(t, thick=1.25), lashes(t, 1.3), irises(t, size=0.64)
    paint_all(P, t)
    return t, P


def _not_cuff(t):
    sh, el = (np.asarray(t["landmarks"][k]) for k in ("shoulder_l", "elbow_l"))

    def cut(p):
        q = np.abs(p) * [1, 0, 0] + p * [0, 1, 1]
        u = ((q - sh) @ (el - sh)) / ((el - sh) @ (el - sh))
        return not 0.72 < u.mean() < 0.98
    return cut


def scarf(b, t):
    """An amber neckerchief: a roll around the neck and a point on the shirt."""
    lm = t["landmarks"]
    q = Quads()
    n, m = 16, 6
    mid = np.array([0.0, lm["neck"][1] - 0.004, lm["neck"][2] - 0.010])
    rings = []
    for i in range(n):
        a = 2 * math.pi * i / n
        front = max(0.0, math.cos(a))
        c = mid + np.array([math.sin(a) * 0.066, -math.cos(a) * 0.066 - 0.010 * front, -0.030 * front ** 1.5])
        out = np.array([math.sin(a), -math.cos(a), 0.0])
        rings.append(q.add([c + (out * math.cos(b_) * 0.016 + np.array([0, 0, 1]) * math.sin(b_) * 0.023) for b_ in np.linspace(0, 2 * math.pi, m, endpoint=False)]))
    for i in range(n):
        q.bridge(rings[i], rings[(i + 1) % n], "scarf")
    tree = BVHTree.FromObject(b, bpy.context.evaluated_depsgraph_get())
    prev = None
    for k, (w, z) in enumerate(((0.020, 0.0), (0.034, -0.030), (0.026, -0.070), (0.004, -0.115))):
        row = []
        for x, dy in ((-w, 0.0), (0, -0.007), (w, 0.0)):
            p = np.array([x, -0.2, mid[2] - 0.034 + z])
            h = tree.ray_cast(Vector(p), Vector((0, 1, 0)))[0]
            row.append((x, (h[1] if h else -0.06) - 0.010 - (0.012 if k == 0 else 0) + dy, p[2]))
        cur = q.add(row + [(r[0], r[1] + 0.006, r[2]) for r in row[::-1]])
        if prev:
            q.bridge(prev, cur, "scarf_end")
        else:
            q.face(cur[:2] + cur[4:], "scarf_end")
            q.face(cur[1:5], "scarf_end")
        prev = cur
    q.face(prev[:2] + prev[4:], "scarf_end")
    q.face(prev[1:5], "scarf_end")
    return q.object("scarf")


def paint_all(P, t):
    lm = t["landmarks"]

    def skin(r, c, n):
        if r.startswith("eyeball"):
            return WHITE
        if r == "mouth_bag":
            return MOUTH
        if r == "lips":
            return LIP
        return SKIN

    def cloak(r, c, n):
        if r.endswith("_lining"):
            return LINING
        if r == "coat_collar_edge":
            return AMBER
        return COAT_D if r == "hem" and c[2] < 0.6 else COAT

    flat = lambda col: (lambda r, c, n: col)
    rules = {"body": skin, "coat": cloak, "shirt": flat(SHIRT), "trousers": flat(TROUSERS), "cuffs": flat(AMBER), "scarf": lambda r, c, n: AMBER if r == "scarf" else AMBER_D,
             "boots": lambda r, c, n: BOOT_D if c[2] < 0.022 or r == "hem" else BOOT, "strap": flat(STRAP), "belt": flat(STRAP), "trim_l": flat(AMBER), "trim_r": flat(AMBER),
             "bag": lambda r, c, n: STRAP if r == "flap" else (120, 74, 44), "clasp": flat(BRASS), "buckle": flat(BRASS),
             "hair": lambda r, c, n: HAIR_D if r.startswith("lock") or r == "scalp_cap" else HAIR, "brows": flat(HAIR_D), "lashes": flat(INK),
             "irises": lambda r, c, n: IRIS if r.startswith("iris") else INK if r.startswith("pupil") else WHITE}
    for k, o in P.items():
        color(o, rules.get(k) or (flat(BRASS) if k.startswith("button") else flat((255, 0, 255))))


HIDES = ("shirt", "trousers", "boots", "coat")


def dressed(tier="full"):
    """The whole person on their skeleton: (table, mesh, armature)."""
    t, P = geometry(tier)
    b, J = P["body"], {}
    arm = humanoid(b, tier, helpers=tier == "full", name="lamplighter_rig")
    face = face_joints(t)
    J.update(face)
    tail, lock = tail_joints(P["coat"], chains=5, links=2), lock_joints(P["hair"])
    J.update(tail)
    J.update(lock)
    add_joints(arm, J)
    face_bind(b, t)
    for side, n in (("l", "leftEye"), ("r", "rightEye")):
        for k in (["irises"], ["eyeball"]):
            o = P.get(k[0]) or b
            ids = {i for p, r in zip(o.data.polygons, _read(o)[2]) if r.endswith(f"_{side}") and r.startswith(("iris", "pupil", "eye_light", "eyeball")) for i in p.vertices}
            for i in ids:
                _give(o, i, {n: 1.0})
    for k in ("shirt", "trousers", "boots", "cuffs", "scarf", "belt"):
        wear(P[k], b)
    wear(P["coat"], b, tail)
    copy_weights(P["strap"], b)
    for k in ("trim_l", "trim_r", "button_1", "button_2", "button_3"):
        copy_weights(P[k], P["coat"])
    for k in ("bag", "clasp", "buckle"):
        rigid(P[k], "hips")
    hair_weights(P["hair"], lock)
    copy_weights(P["brows"], b)
    rigid(P["lashes"], "head")
    face_bind(P["lashes"], t)
    hide_under(b, [P[k] for k in HIDES], reach=0.05)
    o = joined(list(P.values()), "lamplighter", HUMANOID_TIERS[tier]["max_weights"])
    for x in P.values():
        bpy.data.objects.remove(x)
    o.parent = arm
    o.modifiers.new("Armature", 'ARMATURE').object = arm
    return t, o, arm, tail


def clips(t, arm, tail, names=("idle", "walk", "run", "wave")):
    acts = build_clips(arm, names)
    for a in acts.values():
        tail_follow(arm, a, tail, t)
    return acts
