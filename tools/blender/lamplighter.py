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
import bmesh, bpy, json, math, os, struct, sys, zlib
import numpy as np

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
NS = globals()
for _f in ("body_tools", "rig_tools", "humanoid_clips", "hair_tools", "cloth_tools", "face_tools", "normal_tools", "paint_tools", "trino_export"):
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
    "fringe": {"roots": [(-50, 54, 54, 7), (-62, 66, 76, 5)], "len": 0.29, "flow": "down", "sweep": 0.35, "width": 0.23, "hang": 0.7, "lift": 0.030},
    # The two loose locks of the brief: they are what the springs move. They lie on
    # the hair (0.05 heads over the skin) or a gap shows between them and the head.
    "loose": [{"root": (8, 82), "through": [(0.056, 0.266, 0.470), (0.107, 0.379, 0.353), (0.150, 0.414, 0.204), (0.169, 0.411, 0.112)], "width": 0.17},
              {"root": (-150, 30), "through": [(-0.208, -0.390, 0.078), (-0.192, -0.378, -0.060), (-0.185, -0.390, -0.200)], "width": 0.15}],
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


def bag(t, n=12, rows=None):
    """The lamp pouch on the left hip: a rounded box, a flap and its clasp."""
    q = Quads()
    c = np.array([0.222, 0.022])
    rows = rows or [(0.872, 0.020, 0.042), (0.880, 0.029, 0.052), (0.915, 0.034, 0.057), (0.955, 0.034, 0.058), (0.957, 0.038, 0.062), (0.995, 0.034, 0.058), (1.012, 0.022, 0.046)]
    rings = []
    for z, rx, ry in rows:
        ring = []
        for i in range(n):
            a = 2 * math.pi * (i + 0.5) / n
            ring.append((c[0] + (z - 0.94) * 0.10 + rx * _power(math.cos(a), 3.0), c[1] + ry * _power(math.sin(a), 3.0), z))
        rings.append(q.add(ring))
    for k, (a, b) in enumerate(zip(rings, rings[1:])):
        q.bridge(a, b, "flap" if k >= len(rows) // 2 else "bag")
    q.cap(rings[0], 3 if n == 12 else 1, "bag")
    q.cap(rings[-1], 3 if n == 12 else 1, "flap")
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
    P["boots"] = garment(P["body"], ["shin", "ankle", "heel", "foot", "ball", "toes"], lambda p: 0.014 + 0.012 * min(1.0, abs(p[2] - 0.12) / (0.25 if p[2] > 0.12 else 0.10)),
                         thick=0.022, name="boots", cut=lambda p: p[:, 2].min() > top)  # the rim reaches the trousers: no hole beside the leg
    for v in P["boots"].data.vertices:  # the sole stands on the ground, not a skin's thickness in it
        v.co.z = max(v.co.z, 0.0)
    P["coat"] = coat(P["body"], t, length=0.565, collar=0.042, open_front=2, flare=0.14, folds=6, depth=0.012, seed=3)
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


def scarf(b, t, n=16, m=6):
    """An amber neckerchief: a roll around the neck and a point on the shirt."""
    lm = t["landmarks"]
    q = Quads()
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
            return tuple(int(0.45 * a + 0.55 * b) for a, b in zip(LIP, SKIN))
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


def _surface_curve(obj, pts):
    """Snap a polyline of 3D points onto `obj`'s surface so painted seams conform."""
    tree = BVHTree.FromObject(obj, bpy.context.evaluated_depsgraph_get())
    return [tuple(tree.find_nearest(Vector(p))[0]) for p in pts]


def _ring_on(obj, z, a0, a1, n=72, r=0.30):
    """Horizontal arc around `obj` at height `z` (degrees from -Y front toward +X)."""
    ang = np.radians(np.linspace(a0, a1, n))
    return _surface_curve(obj, [(math.sin(a) * r, -math.cos(a) * r, z) for a in ang])


def _ray_seam_on(obj, az_deg, z0, z1, n=48, r=0.45):
    """Vertical seam snapped along constant azimuth angle `az_deg` (0 = -Y front, 180 = +Y back)."""
    tree = BVHTree.FromObject(obj, bpy.context.evaluated_depsgraph_get())
    a = math.radians(az_deg)
    dx, dy = math.sin(a), -math.cos(a)
    pts = []
    for z in np.linspace(z0, z1, n):
        orig = Vector((dx * r, dy * r, float(z)))
        hit = tree.ray_cast(orig, Vector((-dx, -dy, 0.0)))[0]
        if hit is not None:
            pts.append(tuple(hit))
    return pts


def paint_lamplighter_texture(P, t, tex_out=None, size=1024):
    """Unwrap every PC/Web piece into one deterministic 1024 texture and paint it
    by rule in the sheet's palette (`paint_tools`, issue #401). Vertex colors on
    the textured mesh are then set white so baked AO modulates the texture cleanly."""
    objs = list(P.values())
    per_region = {
        "face": 2.2, "jaw": 1.8, "lips": 2.6, "mouth_ring": 2.2,
        "lid*": 2.2, "socket*": 2.0, "eyeball*": 2.0, "iris*": 2.8, "pupil*": 2.6, "eye_light*": 2.0,
        "eyebrow*": 2.0, "lash*": 2.0, "ear*": 1.5,
        "palm*": 1.6, "thumb*": 1.6, "index*": 1.6, "middle*": 1.6, "ring*": 1.6, "little*": 1.6,
        "button": 2.2, "clasp": 2.2, "trim": 1.5, "belt": 1.5, "strap": 1.3, "bag": 1.4, "flap": 1.4,
        "coat_lining": 0.55, "scalp_cap": 0.45, "mouth_bag": 0.5, "scalp": 0.5,
    }
    uv_rep = atlas(objs, seams="parts", per_region=per_region, size=size, margin=4, limit=1.6)
    tex = canvas(objs, size=size)
    lm = t["landmarks"]
    ex, ey, ez = lm["eye_l"]
    mx, my, mz = lm["mouth"]
    wz = lm["waist"][2]

    # ---- 1. Coat: fine wool cloth grain, tailored seams, collar and hem ----
    coat_o = P["coat"]
    coat_outer = ["chest", "waist", "shoulder*", "upper_arm*", "elbow*", "coat_tail", "coat_collar", "hem"]
    waist_seam = _ring_on(coat_o, wz, 22, 338, n=84, r=0.30)
    waist_stitch = _ring_on(coat_o, wz + 0.0055, 22, 338, n=84, r=0.30)
    back_center = _ray_seam_on(coat_o, 180.0, 0.48, 1.41, n=48)
    back_p_l = _ray_seam_on(coat_o, 152.0, 0.48, 1.36, n=44)
    back_p_r = _ray_seam_on(coat_o, 208.0, 0.48, 1.36, n=44)
    hem_stitch = _ring_on(coat_o, 0.486, 22, 338, n=84, r=0.38)
    paint(tex, coat_o, [
        {"op": "fill", "within": "*", "color": COAT},
        {"op": "gradient", "within": coat_outer, "axis": "z", "stops": [(0.47, (40, 64, 80)), (0.95, COAT), (1.45, (59, 92, 112))]},
        {"op": "fill", "within": "coat_lining", "color": LINING},
        {"op": "fill", "within": "coat_collar_edge", "color": AMBER},
        # Fine brushed-wool twill + soft organic wool mottle (no coarse checkerboard).
        {"op": "weave", "within": coat_outer, "scale": 0.0065, "strength": 0.022, "twill": 0.85, "mottle": 0.036, "seed": 11},
        {"op": "grain", "within": coat_outer, "scale": 0.014, "strength": 0.022, "octaves": 2, "seed": 13},
        {"op": "weave", "within": "coat_lining", "scale": 0.008, "strength": 0.018, "mottle": 0.02, "seed": 12},
        # Tailored seams: crisp waist seam (matches sheet.png) + subtle back panel seams.
        {"op": "line", "loop": ("points", waist_seam, False), "within": coat_outer, "width": 0.0034, "color": (28, 46, 59), "opacity": 0.80},
        {"op": "line", "loop": ("points", waist_stitch, False), "within": coat_outer, "width": 0.0020, "dash": 0.006, "gap": 0.004, "color": (74, 112, 134), "opacity": 0.65},
        {"op": "shade", "loop": ("points", waist_seam, False), "within": coat_outer, "width": 0.018, "strength": 0.11, "below": True},
        {"op": "line", "loop": ("points", back_center, False), "within": coat_outer, "width": 0.0032, "color": (28, 46, 59), "opacity": 0.72},
        {"op": "line", "loop": ("points", back_p_l, False), "within": coat_outer, "width": 0.0028, "color": (30, 49, 62), "opacity": 0.60},
        {"op": "line", "loop": ("points", back_p_r, False), "within": coat_outer, "width": 0.0028, "color": (30, 49, 62), "opacity": 0.60},
        {"op": "line", "loop": ("between", "shoulder*", "upper_arm*"), "within": coat_outer, "width": 0.0030, "color": (28, 46, 59), "opacity": 0.58},
        {"op": "line", "loop": ("between", "chest", "coat_collar"), "within": coat_outer, "width": 0.0036, "color": (26, 42, 54), "opacity": 0.78},
        {"op": "line", "loop": ("between", "coat_collar", "coat_collar_edge"), "within": "coat_collar", "width": 0.0032, "color": (26, 42, 54), "opacity": 0.80},
        {"op": "shade", "loop": ("between", "chest", "coat_collar"), "within": ["chest", "shoulder*"], "width": 0.024, "strength": 0.14, "below": True},
        {"op": "line", "loop": ("points", hem_stitch, False), "within": coat_outer, "width": 0.0024, "dash": 0.007, "gap": 0.004, "color": (76, 114, 136), "opacity": 0.72},
        {"op": "shade", "loop": ("border", "hem"), "within": ["coat_tail", "hem"], "width": 0.024, "strength": 0.14},
    ])

    # ---- 2. Trim, cuffs, scarf (crisp golden-amber accents) ----
    for k in ("trim_l", "trim_r"):
        paint(tex, P[k], [
            {"op": "fill", "within": "*", "color": AMBER},
            {"op": "weave", "within": "*", "scale": 0.0065, "strength": 0.016, "mottle": 0.018, "seed": 21},
            {"op": "line", "loop": ("crease", "*", 55), "within": "*", "width": 0.0024, "color": AMBER_D, "opacity": 0.82},
        ])
    paint(tex, P["cuffs"], [
        {"op": "fill", "within": "*", "color": AMBER},
        {"op": "weave", "within": "*", "scale": 0.0065, "strength": 0.020, "twill": 0.8, "mottle": 0.025, "seed": 22},
        {"op": "shade", "loop": ("border", "hem"), "within": "*", "width": 0.012, "strength": 0.14},
        {"op": "line", "loop": ("border", "hem"), "within": "*", "offset": 0.007, "width": 0.0022, "dash": 0.006, "gap": 0.004, "color": (164, 102, 38), "opacity": 0.80},
    ])
    paint(tex, P["scarf"], [
        {"op": "fill", "within": "scarf", "color": AMBER},
        {"op": "fill", "within": "scarf_end", "color": AMBER_D},
        {"op": "gradient", "within": "scarf_end", "axis": "z", "stops": [(1.28, AMBER), (1.36, AMBER_D), (1.42, (152, 92, 34))]},
        {"op": "weave", "within": "*", "scale": 0.006, "strength": 0.020, "mottle": 0.022, "seed": 23},
        {"op": "line", "loop": ("crease", "scarf_end", 55), "within": "scarf_end", "width": 0.0022, "color": (154, 94, 34), "opacity": 0.65},
    ])

    # ---- 3. Shirt & trousers ----
    shirt_o = P["shirt"]
    placket = _ray_seam_on(shirt_o, 0.0, 1.04, 1.41, n=28)
    paint(tex, shirt_o, [
        {"op": "fill", "within": "*", "color": SHIRT},
        {"op": "weave", "within": "*", "scale": 0.006, "strength": 0.016, "twill": 0.2, "mottle": 0.016, "seed": 31},
        {"op": "line", "loop": ("points", placket, False), "within": ["chest", "waist"], "width": 0.0028, "color": (176, 166, 145), "opacity": 0.85},
        {"op": "line", "loop": ("points", placket, False), "within": ["chest", "waist"], "offset": 0.0055, "width": 0.0018, "dash": 0.005, "gap": 0.004, "color": (184, 174, 152), "opacity": 0.70},
        {"op": "gradient", "within": "*", "axis": "z", "stops": [(1.02, (198, 188, 164)), (1.12, SHIRT), (1.44, SHIRT)], "opacity": 0.48},
    ])
    trou_o = P["trousers"]
    paint(tex, trou_o, [
        {"op": "fill", "within": "*", "color": TROUSERS},
        {"op": "gradient", "within": "*", "axis": "z", "stops": [(0.34, (70, 56, 50)), (0.65, TROUSERS), (1.06, (82, 66, 58))]},
        {"op": "weave", "within": "*", "scale": 0.0065, "strength": 0.020, "twill": 1.0, "mottle": 0.028, "seed": 32},
        {"op": "shade", "loop": ("between", "pelvis", "thigh*"), "within": "*", "width": 0.04, "strength": 0.12},
    ])

    # ---- 4. Leather: belt, strap, bag, boots ----
    for k, seed in (("belt", 41), ("strap", 42)):
        o = P[k]
        paint(tex, o, [
            {"op": "fill", "within": "*", "color": STRAP},
            {"op": "grain", "within": "*", "scale": 0.0065, "strength": 0.11, "octaves": 2, "seed": seed},
            {"op": "line", "loop": ("crease", "*", 55), "within": "*", "width": 0.0042, "color": (86, 55, 32), "opacity": 0.85},
            {"op": "line", "loop": ("crease", "*", 55), "within": "*", "offset": 0.0055, "width": 0.0022, "dash": 0.0055, "gap": 0.004, "color": (214, 164, 92), "opacity": 0.85},
        ])
    bag_o = P["bag"]
    flap_band = _surface_curve(bag_o, [(0.222 + math.cos(a) * 0.08, 0.022 + math.sin(a) * 0.09, 0.974) for a in np.linspace(-math.pi, math.pi, 48)])
    paint(tex, bag_o, [
        {"op": "fill", "within": "bag", "color": (118, 72, 42)},
        {"op": "fill", "within": "flap", "color": STRAP},
        {"op": "grain", "within": "*", "scale": 0.006, "strength": 0.10, "octaves": 2, "seed": 43},
        {"op": "shade", "loop": ("between", "flap", "bag"), "within": "bag", "width": 0.018, "strength": 0.34, "below": True},
        {"op": "line", "loop": ("between", "flap", "bag"), "within": "flap", "width": 0.0032, "color": (86, 55, 32)},
        {"op": "line", "loop": ("between", "flap", "bag"), "within": "flap", "offset": 0.0050, "width": 0.0018, "dash": 0.005, "gap": 0.0035, "color": (214, 164, 92), "opacity": 0.82},
        {"op": "line", "loop": ("points", flap_band, True), "within": "flap", "width": 0.0095, "color": BRASS},
        {"op": "line", "loop": ("points", flap_band, True), "within": "flap", "offset": 0.0052, "width": 0.0018, "color": (110, 69, 27), "opacity": 0.85},
    ])

    boots_o = P["boots"]
    welt_l = _surface_curve(boots_o, [(0.11 + math.cos(a) * 0.16, -0.05 + math.sin(a) * 0.20, 0.025) for a in np.linspace(0, 2 * math.pi, 40)])
    welt_r = _surface_curve(boots_o, [(-0.11 + math.cos(a) * 0.16, -0.05 + math.sin(a) * 0.20, 0.025) for a in np.linspace(0, 2 * math.pi, 40)])
    cuff_l = _surface_curve(boots_o, [(0.105 + math.cos(a) * 0.12, 0.01 + math.sin(a) * 0.12, 0.368) for a in np.linspace(0, 2 * math.pi, 32)])
    cuff_r = _surface_curve(boots_o, [(-0.105 + math.cos(a) * 0.12, 0.01 + math.sin(a) * 0.12, 0.368) for a in np.linspace(0, 2 * math.pi, 32)])
    paint(tex, boots_o, [
        {"op": "fill", "within": "*", "color": BOOT},
        {"op": "gradient", "within": "*", "axis": "z", "stops": [(0.0, (28, 22, 22)), (0.022, (30, 24, 24)), (0.027, BOOT), (0.20, (66, 53, 50)), (0.37, BOOT), (0.386, (38, 30, 29))]},
        {"op": "grain", "within": "*", "scale": 0.008, "strength": 0.09, "octaves": 2, "seed": 44},
        {"op": "line", "loop": ("points", welt_l, True), "within": "*", "width": 0.0034, "dash": 0.006, "gap": 0.004, "color": (118, 86, 60), "opacity": 0.90},
        {"op": "line", "loop": ("points", welt_r, True), "within": "*", "width": 0.0034, "dash": 0.006, "gap": 0.004, "color": (118, 86, 60), "opacity": 0.90},
        {"op": "line", "loop": ("points", cuff_l, True), "within": "*", "width": 0.0026, "dash": 0.006, "gap": 0.004, "color": (102, 82, 72), "opacity": 0.85},
        {"op": "line", "loop": ("points", cuff_r, True), "within": "*", "width": 0.0026, "dash": 0.006, "gap": 0.004, "color": (102, 82, 72), "opacity": 0.85},
        {"op": "patch", "within": "*", "at": (0.105, -0.055, 0.105), "radius": (0.055, 0.035, 0.016), "color": (32, 25, 24), "soft": 0.85, "opacity": 0.30},
        {"op": "patch", "within": "*", "at": (-0.105, -0.055, 0.105), "radius": (0.055, 0.035, 0.016), "color": (32, 25, 24), "soft": 0.85, "opacity": 0.30},
    ])

    # ---- 5. Crisp brass buttons, buckle and clasp ----
    for k in ("button_1", "button_2", "button_3", "buckle", "clasp"):
        o = P[k]
        center = _read(o)[0].mean(0)
        rad = 0.012 if k == "buckle" else 0.0055
        paint(tex, o, [
            {"op": "fill", "within": "*", "color": BRASS},
            {"op": "shade", "loop": ("open", "*"), "within": "*", "width": 0.005, "strength": 0.36},
            {"op": "patch", "within": "*", "at": tuple(center + (0.0, -0.002, 0.002)), "radius": rad, "color": (248, 226, 152), "soft": 0.75, "opacity": 0.65},
            {"op": "line", "loop": ("open", "*"), "within": "*", "width": 0.0022, "color": (132, 88, 34), "opacity": 0.80},
        ])

    # ---- 6. Skin, soft blush, natural lips, hands, eyes, brows, lashes ----
    body_o = P["body"]
    on_face, nz = _face_shape(t)[1], t["landmarks"]["nose_tip"][2]
    paint(tex, body_o, [
        {"op": "fill", "within": "*", "color": SKIN},
        {"op": "fill", "within": "eyeball*", "color": WHITE},
        {"op": "fill", "within": "mouth_bag", "color": MOUTH},
        {"op": "grain", "within": ["face", "jaw", "neck", "ear*", "forearm*", "wrist*", "palm*", "thumb*", "index*", "middle*", "ring*", "little*"],
         "scale": 0.022, "strength": 0.014, "octaves": 2, "seed": 51},
        # Soft rosy blush on cheekbones (sheet palette BLUSH) + subtle nose-bridge & ear warmth.
        {"op": "patch", "within": ["face", "jaw"], "at": (ex + 0.010, ey + 0.012, ez - 0.025), "radius": (0.028, 0.026, 0.017), "color": BLUSH, "soft": 0.92, "opacity": 0.44},
        {"op": "patch", "within": ["face", "jaw"], "at": (-(ex + 0.010), ey + 0.012, ez - 0.025), "radius": (0.028, 0.026, 0.017), "color": BLUSH, "soft": 0.92, "opacity": 0.44},
        {"op": "patch", "within": "face", "at": (0.0, my - 0.015, ez - 0.026), "radius": (0.013, 0.016, 0.012), "color": BLUSH, "soft": 0.92, "opacity": 0.22},
        # Under the nose's tip, its nostrils and the crease beside its wings: the light alone loses them.
        {"op": "patch", "within": "face", "at": (0.0, on_face(0.0, nz - 0.013), nz - 0.013), "radius": (0.016, 0.014, 0.0065), "color": SKIN_D, "soft": 0.90, "opacity": 0.55},
        *({"op": "patch", "within": "face", "at": (sx * 0.0068, on_face(0.0068, nz - 0.0105), nz - 0.0105), "radius": (0.0036, 0.008, 0.0022), "color": (150, 92, 74), "soft": 0.95, "opacity": 0.60} for sx in (1, -1)),
        *({"op": "patch", "within": "face", "at": (sx * 0.0170, on_face(0.0170, nz - 0.004), nz - 0.004), "radius": (0.0036, 0.012, 0.0070), "color": SKIN_D, "soft": 0.95, "opacity": 0.28} for sx in (1, -1)),
        {"op": "patch", "within": "ear*", "at": (0.085, 0.005, ez - 0.010), "radius": (0.035, 0.035, 0.035), "color": BLUSH, "soft": 0.85, "opacity": 0.22},
        {"op": "patch", "within": "ear*", "at": (-0.085, 0.005, ez - 0.010), "radius": (0.035, 0.035, 0.035), "color": BLUSH, "soft": 0.85, "opacity": 0.22},
        # Clean, soft lip color strictly within `lips` (no dark halo on surrounding skin).
        {"op": "gradient", "within": "lips", "loop": ("between", "lips", "mouth_bag"),
         "stops": [(0.000, (178, 114, 94)), (0.0032, (212, 146, 120)), (0.0072, SKIN)], "opacity": 0.92},
        {"op": "patch", "within": "lips", "at": (0.019, my + 0.005, mz + 0.0005), "radius": (0.0045, 0.005, 0.004), "color": (168, 108, 88), "soft": 0.85, "opacity": 0.24},
        {"op": "patch", "within": "lips", "at": (-0.019, my + 0.005, mz + 0.0005), "radius": (0.0045, 0.005, 0.004), "color": (168, 108, 88), "soft": 0.85, "opacity": 0.24},
        {"op": "patch", "within": ["jaw", "mouth_ring"], "at": (0.0, my - 0.002, mz - 0.013), "radius": (0.014, 0.014, 0.006), "color": SKIN_D, "soft": 0.90, "opacity": 0.16},
        # Subtle upper-lid warmth only (keeps under-eyes bright and fresh!) + under-chin neck shade.
        {"op": "patch", "within": ["lid*", "socket*"], "at": (ex, ey + 0.004, ez + 0.013), "radius": (0.018, 0.016, 0.007), "color": SKIN_D, "soft": 0.85, "opacity": 0.24},
        {"op": "patch", "within": ["lid*", "socket*"], "at": (-ex, ey + 0.004, ez + 0.013), "radius": (0.018, 0.016, 0.007), "color": SKIN_D, "soft": 0.85, "opacity": 0.24},
        {"op": "shade", "loop": ("between", "jaw", "neck"), "within": ["neck", "jaw"], "width": 0.042, "strength": 0.16, "below": True},
        # Hands: subtle warm knuckle/fingertip tint, soft web & palm crease definition.
        {"op": "fill", "within": ["thumb*", "index*", "middle*", "ring*", "little*"], "color": BLUSH, "opacity": 0.15},
        {"op": "shade", "loop": ("border", "web*"), "within": ["palm*", "web*", "thumb*", "index*", "middle*", "ring*", "little*"], "width": 0.016, "strength": 0.10},
        {"op": "shade", "loop": ("between", "palm*", "wrist*"), "within": ["palm*", "wrist*"], "width": 0.022, "strength": 0.08},
    ])
    paint(tex, P["irises"], [
        {"op": "fill", "within": "iris*", "color": IRIS},
        {"op": "gradient", "within": "iris*", "axis": "z", "stops": [(ez - 0.014, (98, 148, 128)), (ez, IRIS), (ez + 0.014, (44, 72, 62))]},
        {"op": "line", "loop": ("open", "iris*"), "within": "iris*", "width": 0.0024, "color": (43, 69, 60)},
        {"op": "fill", "within": "pupil*", "color": INK},
        {"op": "fill", "within": "eye_light*", "color": WHITE},
    ])
    paint(tex, P["brows"], [
        {"op": "fill", "within": "*", "color": HAIR_D},
        {"op": "strands", "within": "*", "scale": 0.003, "stretch": 4.0, "strength": 0.12, "seed": 52},
    ])
    paint(tex, P["lashes"], [{"op": "fill", "within": "*", "color": INK}])

    # ---- 7. Hair: rich russet crown-to-nape value gradient + directional hair strands ----
    hair_o = P["hair"]
    paint(tex, hair_o, [
        {"op": "fill", "within": "hair", "color": HAIR},
        {"op": "fill", "within": "lock*", "color": (136, 62, 38)},
        {"op": "fill", "within": "scalp_cap", "color": HAIR_D},
        {"op": "gradient", "within": ["hair", "lock*"], "axis": "z",
         "stops": [(1.46, (104, 44, 28)), (1.60, HAIR), (1.725, (186, 94, 56)), (1.82, HAIR)], "opacity": 0.80},
        {"op": "strands", "within": ["hair", "lock*"], "scale": 0.0045, "stretch": 7.5, "strength": 0.20, "center": (0.0, 0.0, 1.62), "seed": 61},
        {"op": "shade", "loop": ("border", "scalp_cap"), "within": ["hair", "lock*", "scalp_cap"], "width": 0.024, "strength": 0.14},
    ])

    unseen = tex.unseen()
    if unseen["unseen_pct"] > 0:
        fill_unseen(tex, objs, how="region")
    if tex_out is not None:
        tex.save(tex_out)
    # Textured mesh carries white vertex colors so manifest `ao` modulates the texture cleanly.
    for o in objs:
        color(o, lambda *_: (255, 255, 255))
    return tex, uv_rep


def write_console_tex_placeholders():
    """Tiny white overrides for consoles (which keep vertex colors + face cells, never
    drawing the 1024 PC/Web character atlas; mirrors `selftest_photo`)."""
    for plat, side in (("n64", 4), ("3ds", 8)):
        px = np.full((side, side, 4), 1.0, float)
        path = os.path.join(ROOT, "assets", plat, "sprites", "lamplighter", "lamplighter.png")
        _write_png(path, px, (1.0, 1.0, 1.0))


HIDES = ("shirt", "trousers", "boots", "coat")


def dressed(tier="full", tex_out=None):
    """The whole person on their skeleton: (table, mesh, armature, tail)."""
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
    copy_weights(P["coat"], b)
    tail_weights(P["coat"], tail, hold=0.10)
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
    if tier == "full":
        _, uv_rep = paint_lamplighter_texture(P, t, tex_out=tex_out, size=1024)
        print(f"LAMPLIGHTER_TEX size={uv_rep['size']} density={uv_rep['density_px_per_m']}px/m "
              f"face={uv_rep['regions']['face']['px_per_m']}px/m stretch_face={uv_rep['regions']['face']['stretch_worst']} "
              f"waste={uv_rep['waste_pct']}% overlap={uv_rep['overlap_texels']}")
    o = joined(list(P.values()), "lamplighter", HUMANOID_TIERS[tier]["max_weights"])
    for x in P.values():
        bpy.data.objects.remove(x)
    o.parent = arm
    o.modifiers.new("Armature", 'ARMATURE').object = arm
    return t, o, arm, tail


CLIPS = {
    # Up to a lamp: the arm starts bent, so that its first frame shows the elbow.
    "reach": {
        "frames": 40, "loop": False, "apart": 0.0,
        "hips": {"bob": 0.0, "low_at": 0.0, "sway": 0.010, "sink": 0.008},
        "pose": {
            "hips": (1, [(0, 0), (0.45, -5), (1, 0)], 0),
            "spine": ([(0, 2), (0.45, -3), (1, 2)], [(0, 0), (0.45, -4), (1, 0)], 0),
            "chest": ([(0, 2), (0.45, -5), (1, 2)], [(0, 0), (0.45, -7), (1, 0)], [(0, 0), (0.45, 3), (1, 0)]),
            "head": ([(0, -4), (0.45, -16), (1, -4)], [(0, -4), (0.45, -8), (1, -4)], 0),
            "Shoulder": (0, 0, -3), "UpperArm": (0, 0, -36), "LowerArm": (14, 6, 0),
            **HAND_RELAXED,
            "leftShoulder": (0, 0, [(0, 0), (0.45, 12), (1, 0)]),
            "leftUpperArm": ([(0, 34), (0.45, 96), (1, 34)], 0, [(0, -34), (0.45, -12), (1, -34)]),
            "leftLowerArm": ([(0, 92), (0.45, 22), (1, 92)], 0, 0),
        },
    },
    # Down on a seat of 45 cm behind the heels, and there it stays.
    "sit": {
        "frames": 40, "loop": False, "apart": 0.0,
        "hips": {"bob": 0.0, "low_at": 0.0, "sway": 0.0, "sink": 0.008, "back": [(0, 0), (0.75, 0.44), (1, 0.44)], "down": [(0, 0), (0.15, 0.03), (0.80, 0.46), (1, 0.46)]},
        "pose": {
            "hips": ([(0, 0), (0.4, 24), (0.85, -4), (1, -4)], 0, 0),
            "spine": ([(0, 1), (0.4, 12), (1, 4)], 0, 0), "chest": ([(0, 1), (0.4, 8), (1, 4)], 0, 0),
            "head": ([(0, -1), (0.4, -20), (1, -4)], 0, 0),
            "Shoulder": (0, 0, -3),
            "UpperArm": ([(0, 0), (0.4, 34), (1, 24)], 0, -38), "LowerArm": ([(0, 14), (1, 52)], 6, 0),
            **HAND_RELAXED,
        },
    },
}
NAMES = ("idle", "walk", "run", "reach", "sit")


def _lift_sit_coat(arm, action, tail, scale=1.18):
    """Give seated front/side coat chains extra clearance over the 7 mm trousers."""
    ad = arm.animation_data_create()
    ad.action = action
    if getattr(action, "slots", None):
        ad.action_slot = action.slots[0]
    roots = [n for n in sorted(tail) if n.endswith("_1")]
    f0, f1 = (int(round(f)) for f in action.frame_range)
    for f in range(f0, f1 + 1):
        bpy.context.scene.frame_set(f)
        for n in roots:
            pb = arm.pose.bones[n]
            q = pb.rotation_quaternion.copy()
            axis, angle = q.to_axis_angle()
            if angle > math.radians(10.0):
                pb.rotation_quaternion = Quaternion(axis, min(angle * scale, math.radians(108.0)))
                pb.keyframe_insert("rotation_quaternion", frame=f, group=n)


def clips(t, arm, tail, names=NAMES):
    HUMANOID_CLIPS.update(CLIPS)
    acts = build_clips(arm, names)
    if tail:
        for name, a in acts.items():
            margin = 0.056 if name == "sit" else 0.050 if name == "run" else 0.044
            hang = 0.15 if name == "sit" else 0.35 if name == "run" else 0.40
            tail_follow(arm, a, tail, t, margin=margin, hang=hang)
            if name == "sit":
                _lift_sit_coat(arm, a, tail)
    return acts


# ---- the 3DS: one skin, two weights, clothes painted where they lie flat ----

HAIR_LOW = {"line": 24.0, "sides": {"roots": [(66, 74, 40, 1), (-74, -66, 40, 1)], "len": 0.44, "flow": "down", "width": 0.28, "hang": 0.8, "lift": 0.016},
            "fringe": {"roots": [(-46, 52, 56, 4)], "len": 0.42, "flow": "down", "sweep": 0.35, "width": 0.36, "hang": 0.7, "lift": 0.030},
            "loose": HAIR_STYLE["loose"]}


def dressed_low(t=None):
    t = t or table()
    P = {"body": body(t, "low")}
    b = P["body"]
    P["coat"] = coat(b, t, length=0.565, rows=2, collar=0.042, open_front=1, flare=0.10, folds=6, depth=0.012, seed=3)
    P["hair"] = _drop(hair(b, t, HAIR_LOW, "low"), lambda r, c: r == "scalp_cap")
    P["shell"] = _shell(t, 0.012)
    way = _strap_path(t)
    P["strap"] = strap([way[i] for i in (0, 6, 12, 15, 17, 19, 21, 23, 27, 33, 39)], [P["coat"], b], width=0.040, thick=0.008, lift=0.007, name="strap", taut=3, closed=False)
    P["bag"], clasp = bag(t, 4, [(0.872, 0.034, 0.058), (0.955, 0.040, 0.066), (1.012, 0.028, 0.052)])
    bpy.data.objects.remove(clasp)
    P["scarf"] = scarf(b, t, 8, 3)
    lm = t["landmarks"]
    knee, cuff = 0.385, _not_cuff(t)

    def skin(r, c, n):
        stem = r.rpartition("_")[0] if r.endswith(("_l", "_r")) else r
        if stem in ("ankle", "heel", "foot", "ball", "toes") or (stem == "shin" and c[2] < knee):
            return BOOT_D if c[2] < 0.02 else BOOT
        if stem in ("pelvis", "crotch", "thigh", "knee", "shin"):
            return STRAP if stem == "pelvis" and c[2] > 1.02 else TROUSERS
        if stem in ("waist", "chest", "shoulder", "neck_low"):
            return SHIRT
        return SKIN

    def cloak(r, c, n):
        if r.endswith("_lining"):
            return LINING
        if r in ("coat_collar_edge", "hem"):
            return AMBER
        if r.startswith("upper_arm") and not cuff(np.array([c])):
            return AMBER
        return COAT
    for k, rule in {"body": skin, "coat": cloak, "hair": lambda r, c, n: HAIR if r == "hair" else HAIR_D, "shell": lambda *_: HAIR, "strap": lambda *_: STRAP,
                    "bag": lambda r, c, n: STRAP if r == "flap" else (120, 74, 44), "scarf": lambda r, c, n: AMBER if r == "scarf" else AMBER_D}.items():
        color(P[k], rule)
    arm = humanoid(b, "low", name="lamplighter_rig")
    tail, lock = tail_joints(P["coat"], chains=5, links=1), lock_joints(P["hair"], links=1)
    add_joints(arm, {**tail, **lock})
    copy_weights(P["coat"], b)
    tail_weights(P["coat"], tail, hold=0.10)
    for k in ("strap", "scarf"):
        copy_weights(P[k], b, limit=2)
    rigid(P["bag"], "hips")
    rigid(P["shell"], "head")
    hair_weights(P["hair"], lock)
    plates = face_plates(t, "low", head=b)
    # What the clothes and the hair cover whatever the pose.
    top, skull = lm["neck"][2] - 0.01, lm["chin"][2] + 0.80 * (lm["skull_top"][2] - lm["chin"][2])
    _drop(b, lambda r, c: r.startswith("shoulder") or (r in ("chest", "waist") and (c[1] > 0.0 or abs(c[0]) > 0.075))
          or (r == "pelvis" and c[1] > 0.0 and c[2] > lm["hip_l"][2]) or (r.startswith("upper_arm") and cuff(np.array([c]))) or (r == "scalp" and c[2] > skull))
    return t, _lighter(_skinned(P, arm, 2), arm, 1464, 2), arm, tail, plates


def _lighter(o, arm, limit, weights):
    """Down to `limit` triangles where nobody looks: the feet and the hands first."""
    n = sum(len(p.vertices) - 2 for p in o.data.polygons)
    if n <= limit:
        return o
    small = ("Hand", "Foot", "Toes", "LowerLeg")
    g = o.vertex_groups.new(name="_small")
    names = {x.index: x.name for x in o.vertex_groups}
    for v in o.data.vertices:
        w = sum(e.weight for e in v.groups if names[e.group].endswith(small))
        if w > 0.5:
            g.add([v.index], 1.0, 'REPLACE')
    o.modifiers.clear()
    m = o.modifiers.new("d", 'DECIMATE')
    m.ratio, m.vertex_group, m.vertex_group_factor = limit / n, "_small", 6.0
    m.use_symmetry, m.symmetry_axis = False, 'X'
    with bpy.context.temp_override(object=o, active_object=o, selected_objects=[o]):
        bpy.ops.object.modifier_apply(modifier="d")
    o.vertex_groups.remove(o.vertex_groups["_small"])
    return _skinned({"all": o}, arm, weights)


def _drop(o, test):
    """Takes away the faces whose (region, center) pass the test."""
    co, faces, reg, _ = _read(o)
    bm = bmesh.new()
    bm.from_mesh(o.data)
    bm.faces.ensure_lookup_table()
    bmesh.ops.delete(bm, geom=[bm.faces[i] for i, (f, r) in enumerate(zip(faces, reg)) if test(r, co[list(f)].mean(0))], context='FACES')
    bm.to_mesh(o.data)
    bm.free()
    return o


def _skinned(P, arm, limit):
    o = joined(list(P.values()), "lamplighter", limit)
    for x in P.values():
        bpy.data.objects.remove(x)
    o.parent = arm
    o.modifiers.new("Armature", 'ARMATURE').object = arm
    return o


# ---- the N64: twelve rigid pieces, vertex colors --------------------------

ON = {"left_hand": "leftLowerArm", "right_hand": "rightLowerArm", "pelvis": "chest"}


def _panel(t, a0, a1, cols, name, joint, lining=True):
    """A stiff piece of the coat's tail between two angles from the front."""
    q = Quads()
    grid = []
    for z, r in ((1.085, -0.014), (0.80, 0.045), (0.468, 0.095)):
        row = []
        for i in range(cols + 1):
            a = math.radians(a0 + (a1 - a0) * i / cols)
            row.append((math.sin(a) * (0.172 + r), -math.cos(a) * (0.128 + r) + 0.004, z))
        grid.append(q.add(row))
    for a, b in zip(grid, grid[1:]):
        for i in range(cols):
            q.face((b[i], b[i + 1], a[i + 1], a[i]), name)
    outer = len(q.f)
    if lining:
        back = [q.add([(q.v[i][0] * 0.985, q.v[i][1] * 0.985, q.v[i][2]) for i in r]) for r in grid]
        for a, b in zip(back, back[1:]):
            for i in range(cols):
                q.face((a[i], a[i + 1], b[i + 1], b[i]), name + "_lining")
    o = q.object(name, first=len(q.f))
    o["trino_joint"] = joint
    return o


def _shell(t, out=0.020):
    """Hair as one shell with a ragged edge: eight columns, a zigzag of locks."""
    shape, lm = _face_shape(t)[2], t["landmarks"]
    chin, H = lm["chin"][2], lm["skull_top"][2] - lm["chin"][2]
    n, q, rings = 12, Quads(), []
    edge = [0.70, 0.56, 0.62, 0.34, 0.22, 0.10, 0.22, 0.10, 0.22, 0.34, 0.60, 0.54]
    for k, (f, m) in enumerate(((None, 1.0), (0.80, 1.0), (1.01, 0.60))):
        row = []
        for i in range(n):
            h = edge[i] if f is None else f
            a = 2 * math.pi * i / n
            p = np.array([*shape(a, chin + H * min(h, 0.80))[:2]])
            c = np.array([0.0, lm["skull_top"][1]])
            d = p - c
            row.append((*(c + d * m + d / np.linalg.norm(d) * out), chin + H * h))
        rings.append(q.add(row))
    for a, b in zip(rings, rings[1:]):
        q.bridge(a, b, "hair")
    top = q.add([(0.0, lm["skull_top"][1], lm["skull_top"][2] + 0.016)])[0]
    for i in range(0, n, 2):
        q.face((rings[-1][i], rings[-1][(i + 1) % n], rings[-1][(i + 2) % n], top), "hair")
    o = q.object("hair", first=len(q.f))
    o["trino_joint"] = "head"
    return o


DRAWN = {"eye": WHITE, "iris": IRIS, "brow": HAIR_D, "mouth": LIP, "cuff": AMBER}


def _drawn(t):
    """What the N64 draws on its flat faces: eyes, brows, a mouth and the strap,
    as a few colored quads just above the surface."""
    lm, hs, front = t["landmarks"], t["head_scale"], _face_shape(t)[1]
    out = []

    def quad(name, joint, pts):
        q = Quads()
        q.face(tuple(q.add([p])[0] for p in pts), name)
        o = q.object(name, first=1)
        o["trino_joint"] = joint
        out.append(o)

    def on_face(name, x0, x1, za, zb, lift):
        at = lambda x, z: (x, front(x, z) - lift * hs, z)
        quad(name, "head", [at(x0, za[0]), at(x1, za[1]), at(x1, zb[1]), at(x0, zb[0])])

    ex, ez, mz = lm["eye_l"][0], lm["eye_l"][2], lm["mouth"][2]
    for side, s in (("l", 1), ("r", -1)):
        x = lambda a, b: sorted((s * a * hs, s * b * hs))
        w, h = 0.0165, 0.0095 * hs
        c = ex / hs
        on_face(f"eye_{side}", *x(c - w, c + w), (ez - h, ez - h), (ez + h, ez + h), 0.0100)
        on_face(f"iris_{side}", *x(c - 0.0075, c + 0.0075), (ez - h, ez - h), (ez + h, ez + h), 0.0130)
        z0, z1 = ez + 0.019 * hs, ez + 0.025 * hs
        on_face(f"brow_{side}", *x(c - 0.019, c + 0.021), (z0, z0), (z1, z1), 0.0110)
    on_face("mouth", -0.019 * hs, 0.019 * hs, (mz - 0.003 * hs,) * 2, (mz + 0.003 * hs,) * 2, 0.0070)
    # The turned-up sleeves, on the three sides that show.
    for side, s in (("left", 1.0), ("right", -1.0)):
        m = np.array([s, 1.0, 1.0])
        sh, el = np.asarray(lm["shoulder_l"], float) * m, np.asarray(lm["elbow_l"], float) * m
        a = el - sh
        d = a / np.linalg.norm(a)
        up = np.cross(d, (0.0, 1.0, 0.0))
        up *= np.sign(up[2]) / np.linalg.norm(up)
        q, r = Quads(), t["elbow"][0] * 1.42
        ring = [(1, 0.8), (0.75, -1), (-1, -0.8), (-0.75, 1)]  # up (outside, arm down), front
        rows = [q.add([sh + a * f + up * u * r * w + np.array([0, v * r * w, 0]) for u, v in ring]) for f, w in ((0.68, 1.12), (0.95, 1.0))]
        for i in (0, 1, 3):
            j = (i + 1) % 4
            f = (rows[0][i], rows[0][j], rows[1][j], rows[1][i])
            pts = np.array([q.v[k] for k in f], float)
            out_of = pts.mean(0) - (sh + a * 0.815)
            q.face(f if np.dot(np.cross(pts[1] - pts[0], pts[2] - pts[0]), out_of) > 0 else f[::-1], "cuff")
        o = q.object(f"cuff_{side}", first=3)
        o["trino_joint"] = f"{side}UpperArm"
        out.append(o)
    return out


def dressed_parts(far=False, t=None):
    t = t or table()
    lm, P = t["landmarks"], {}
    for o in body_parts(t):
        P[o.name] = o
        o["trino_joint"] = ON.get(o.name, o["trino_joint"])
    for o in _drawn(t) if not far else ():
        if o.name.startswith("cuff"):
            P[o.name] = o
        else:
            bpy.data.objects.remove(o)
    plates = face_plates(t, "parts", head=P["head"]) if not far else []
    P["hair"] = _shell(t)
    P["tail_l"] = _panel(t, 12, 84, 2, "tail_l", "leftUpperLeg", not far)
    P["tail_r"] = _panel(t, -84, -12, 2, "tail_r", "rightUpperLeg", not far)
    P["tail_b"] = _panel(t, 80, 280, 4, "tail_b", "chest", not far)

    def rule(k):
        def f(r, c, n):
            ax = abs(c[0])
            if k == "torso":
                if c[2] > lm["neck"][2] + 0.02:
                    return SKIN
                if n[1] < -0.5 and ax < 0.052:
                    return AMBER if c[2] > 1.38 else SHIRT
                return COAT
            drawn = DRAWN.get(k.split("_")[0])
            if drawn is not None:
                return drawn
            if k.endswith("_upper_arm"):
                return COAT
            if k.endswith("_shin") or k.endswith("_foot"):
                return BOOT
            if k.startswith("tail"):
                return LINING if r.endswith("_lining") else COAT if k == "tail_b" or ax > 0.10 else COAT
            return TROUSERS if k == "pelvis" or k.endswith("_thigh") else HAIR if k == "hair" else SKIN
        return f
    for k, o in P.items():
        color(o, rule(k))
    if far:
        for k, o in P.items():
            m = o.modifiers.new("d", 'DECIMATE')
            m.ratio = 0.55
            bpy.context.view_layer.objects.active = o
            with bpy.context.temp_override(object=o, active_object=o, selected_objects=[o]):
                bpy.ops.object.modifier_apply(modifier="d")
    arm = humanoid(P_joints(t), "parts", name="lamplighter_rig")
    parts_rig(list(P.values()), arm)
    for o in P.values():
        o.parent = None
    return t, _skinned(P, arm, 1), arm, {}, plates


def P_joints(t):
    return body_quads(t, "low")[1]


FACE_EYE_CELLS = ("neutral", "blink", "joy", "anger", "sorrow", "surprise", "look_l", "look_r")
FACE_MOUTH_CELLS = ("neutral", "joy", "anger", "sorrow", "surprise", "a", "i", "u", "e", "o")


def _hex_rgb(s):
    s = s.lstrip("#")
    return tuple(int(s[i:i + 2], 16) / 255.0 for i in (0, 2, 4))


def face_palette():
    """The character's face cell colors from art/lamplighter/sheet.json (0..1 sRGB)."""
    sheet = json.load(open(os.path.join(ROOT, "art", "lamplighter", "sheet.json"), encoding="utf-8"))
    skin_set = set(sheet["part_colors"]["skin"])
    hair_set = set(sheet["part_colors"]["hair"])
    ink = sheet["part_ink"][0]
    pick = lambda pool, want: _hex_rgb(want if want in pool else sorted(pool)[0])
    return {
        "skin": pick(skin_set, "#dea884"),
        "white": pick(skin_set, "#f6f2ea"),
        "iris": pick(skin_set, "#467060"),
        "line": _hex_rgb(ink),
        "pupil": _hex_rgb(ink),
        "brow": pick(hair_set, "#763222"),
        "lip": pick(skin_set, "#ac6f5a"),
        "inside": tuple(c / 255.0 for c in MOUTH),
    }


def _quantize_15(px, palette_rgb):
    """Snap opaque pixels to at most 15 palette colors so N64 CI4 is lossless."""
    opaque = px[..., 3] > 0
    if not opaque.any():
        return px
    pal = np.clip(np.round(np.asarray(palette_rgb, float) * 255.0), 0, 255).astype(np.int32)
    pts = px[opaque, :3].astype(np.int32)
    d2 = ((pts[:, None, :] - pal[None, :, :]) ** 2).sum(axis=2)
    px[opaque, :3] = pal[np.argmin(d2, axis=1)].astype(np.uint8)
    return px


def _write_png(path, rgba, bg_rgb, palette_rgb=None):
    """Deterministic RGBA PNG writer (no timestamps/metadata, atomic replace)."""
    h, w, _ = rgba.shape
    px = np.clip(np.round(rgba * 255.0), 0, 255).astype(np.uint8)
    if palette_rgb is not None:
        _quantize_15(px, palette_rgb)
    # Fill transparent texels with skin RGB so bilinear/3-point filters never bleed black.
    bg = np.clip(np.round(np.asarray(bg_rgb) * 255.0), 0, 255).astype(np.uint8)
    px[px[..., 3] == 0, :3] = bg
    raw = b"".join(b"\x00" + px[y].tobytes() for y in range(h))

    def chunk(tag, data):
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)

    png = (b"\x89PNG\r\n\x1a\n"
           + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
           + chunk(b"IDAT", zlib.compress(raw, level=9))
           + chunk(b"IEND", b""))
    os.makedirs(os.path.dirname(path), exist_ok=True)
    tmp = f"{path}.{os.getpid()}.tmp"
    with open(tmp, "wb") as f:
        f.write(png)
    os.replace(tmp, path)


def face_cells_map():
    return {
        "eyes": {n: f"sprites/lamplighter_eyes_{n}" for n in FACE_EYE_CELLS},
        "mouth": {n: f"sprites/lamplighter_mouth_{n}" for n in FACE_MOUTH_CELLS},
    }


def _mix(a, b, f=0.5):
    return tuple(x * (1.0 - f) + y * f for x, y in zip(a, b))


def write_face_cells():
    """Write the 32x32 eye cells and 32x16 mouth cells as deterministic <=16-color PNGs."""
    pal = face_palette()
    cells = face_cells(pal, size=(32, 32), mouth_size=(32, 16), eye_aspect=2.0)
    eye_pal = [
        pal["white"], pal["iris"], pal["line"], pal["brow"],
        _mix(pal["white"], pal["iris"], 0.35), _mix(pal["white"], pal["iris"], 0.70),
        _mix(pal["white"], pal["line"], 0.35), _mix(pal["white"], pal["line"], 0.70),
        _mix(pal["iris"], pal["line"], 0.50),
        _mix(pal["skin"], pal["line"], 0.50), _mix(pal["skin"], pal["brow"], 0.50),
        _mix(pal["skin"], pal["white"], 0.50),
    ]
    mouth_pal = [
        pal["lip"], pal["inside"], pal["white"], pal["line"],
        _mix(pal["lip"], pal["inside"], 0.50), _mix(pal["lip"], pal["white"], 0.50),
        _mix(pal["lip"], pal["line"], 0.50), _mix(pal["inside"], pal["white"], 0.50),
        _mix(pal["skin"], pal["lip"], 0.50), _mix(pal["skin"], pal["line"], 0.50),
    ]
    out_dir = os.path.join(ROOT, "assets", "shared", "sprites", "lamplighter")
    for part, names, p15 in (("eyes", FACE_EYE_CELLS, eye_pal), ("mouth", FACE_MOUTH_CELLS, mouth_pal)):
        for n in names:
            _write_png(os.path.join(out_dir, f"{part}_{n}.png"), cells[part][n], pal["skin"], p15)
    return cells


MAKE = {"pc": ("lamplighter", lambda: (*dressed(), [])), "3ds": ("lamplighter_3ds", dressed_low),
        "n64": ("lamplighter_n64", dressed_parts), "far": ("lamplighter_n64_far", lambda: dressed_parts(True))}


def face_text(t):
    """assets/art/lamplighter.face.ron: the full model's expressions, gaze and console cells."""
    face_file(os.path.join(ROOT, "assets", "art", "lamplighter.face.ron"), "models/lamplighter", t, cells=face_cells_map(), note="tools/blender/lamplighter.py")


def apply_face_sphere_normals(o, t):
    """Transfer head-fitted sphere normals onto the face skin regions so a toon
    ramp produces one clean cheek shadow line across light angles (#400)."""
    return normals_from(o, face_sphere(t), face_normal_mask(t), fade=0.0)


def apply_toon_attrs(o, t):
    """Mark `_RAMP` (shaded neck/under-chin) and `_LINE` (zero at eyes, brows,
    lashes and mouth) for stylized PC/Web toon rendering (#400)."""
    lm = t["landmarks"]
    chin_z = lm["chin"][2]

    def ramp_rule(r, c, n):
        if r == "neck" or (r == "jaw" and c[2] < chin_z + 0.012 and n[2] < -0.35):
            return 0.34
        return 0.50

    def line_rule(r, c, n):
        if r in FACE_LINE_ZERO_REGIONS or r.startswith(("iris", "pupil", "eye_light", "eyeball", "lid", "socket", "brow", "lash")):
            return 0.0
        return 1.0

    return paint_toon_attrs(o, ramp_rule=ramp_rule, line_rule=line_rule)


def main(tiers, out, sphere_normals=False, toon_attrs=False, write_face=True):
    if "n64" in tiers and "far" not in tiers:
        tiers = [*tiers, "far"]
    cells_written = False
    for tier in tiers:
        bpy.ops.wm.read_factory_settings(use_empty=True)
        name, make = MAKE[tier]
        if tier == "pc":
            tex_out = os.path.join(ROOT, "assets", "shared", "sprites", "lamplighter", "lamplighter.png") if write_face else None
            t, o, arm, tail = dressed("full", tex_out=tex_out)
            plates = []
            if write_face:
                write_console_tex_placeholders()
        else:
            t, o, arm, tail, plates = make()
        o.name = o.data.name = name
        if sphere_normals:
            info = apply_face_sphere_normals(o, t)
            print(f"LAMPLIGHTER_NORMALS {name} edited={info['loops_edited']} mean_deg={info['mean_angle_deg']} max_deg={info['max_angle_deg']}")
        if toon_attrs and tier == "pc":
            apply_toon_attrs(o, t)
        if tier == "pc" and write_face:
            face_text(t)
        if not cells_written and tier in ("pc", "3ds", "n64"):
            write_face_cells()
            cells_written = True
        acts = clips(t, arm, tail, NAMES if tier != "far" else ("idle", "walk", "run"))
        stash_armature_clips(arm, acts)
        got = export_glb([arm.name], os.path.join(out, name + ".glb"))
        plate_info = ""
        if plates:
            plate_dir = os.path.join(ROOT, "assets", "n64" if tier == "n64" else "shared", "models", "lamplighter")
            counts = []
            for pl in plates:
                p_out = os.path.join(plate_dir, f"lamplighter_{pl.name}.glb")
                export_glb([pl.name], p_out, animations=False)
                counts.append(f"{pl.name}={sum(len(p.vertices) - 2 for p in pl.data.polygons)}t")
            plate_info = " plates(" + ", ".join(counts) + ")"
        print(f"LAMPLIGHTER {name}.glb  {sum(len(p.vertices) - 2 for p in o.data.polygons)} triangles, {len(arm.data.bones)} joints, {len(acts)} clips{plate_info}", got["skipped_options"] or "")


if __name__ == "__main__" and "--" in sys.argv:
    _a = sys.argv[sys.argv.index("--") + 1:]
    _sphere = "--sphere-normals" in _a
    _toon = "--toon-attrs" in _a
    _out = os.path.join(ROOT, "assets", "shared", "models", "lamplighter")
    _write_face = True
    if "--out" in _a:
        _i = _a.index("--out")
        _out = _a[_i + 1]
        _write_face = False
        _a = _a[:_i] + _a[_i + 2:]
    _tiers = [x for x in _a if x in MAKE]
    main(_tiers or list(MAKE), _out, sphere_normals=_sphere, toon_attrs=_toon, write_face=_write_face)
