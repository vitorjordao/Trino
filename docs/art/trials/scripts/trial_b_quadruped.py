"""Trial B: Four-legged animal (medium dog) front leg and shoulder (PC tier),
built from scratch using only Quads, bridges, and cap (no body_tools.body/part/body_quads).
Purpose: test what in character-art (and the engine's checks) assumes a human body.
"""
import json
import math
import os
import sys
import time
import bpy
import numpy as np
from mathutils import Vector

REPO = sys.argv[sys.argv.index("--") + 1] if "--" in sys.argv else os.getcwd()
OUT_GLB = sys.argv[sys.argv.index("--") + 2] if "--" in sys.argv and len(sys.argv) > sys.argv.index("--") + 2 else os.path.join(REPO, "target", "trials", "trial_b_quadruped.glb")
OUT_PNG = sys.argv[sys.argv.index("--") + 3] if "--" in sys.argv and len(sys.argv) > sys.argv.index("--") + 3 else os.path.join(REPO, "docs", "art", "trials", "trial_b_quadruped.png")

os.makedirs(os.path.dirname(OUT_GLB), exist_ok=True)
os.makedirs(os.path.dirname(OUT_PNG), exist_ok=True)

t0 = time.time()
bpy.ops.wm.read_factory_settings(use_empty=True)

ns = {}
for fn in ("body_tools.py", "topo_check.py", "qa_render.py", "trino_export.py", "measure_tools.py"):
    exec(open(os.path.join(REPO, "tools", "blender", fn), encoding="utf-8").read(), ns)
Quads = ns["Quads"]

# Coordinate system (Blender Z-up, front = -Y, left = +X, ground = Z=0):
# Medium dog, ~0.58 m at withers:
#   Trunk lies along Y from chest front (y = -0.24) to mid-ribcage (y = +0.16).
#   Left front leg exits low on the +X side of the chest through a 3x3 face hole (12-edge border).
#   Joint chain (other-bodies.md):
#     chest -> scapula_l (withers to shoulder) -> upper_arm_l (shoulder to elbow against chest)
#           -> forearm_l (elbow down to wrist/carpus) -> pastern_l (wrist to paw ball) -> paw_l (toes)

J_SCAPULA  = np.array([0.082, -0.055, 0.490])  # shoulder blade pivot on ribcage
J_SHOULDER = np.array([0.118, -0.068, 0.375])  # glenohumeral joint (center of shoulder exit)
J_ELBOW    = np.array([0.112, -0.020, 0.275])  # elbow tucked against lower ribcage
J_WRIST    = np.array([0.112, -0.032, 0.115])  # carpus (bends backward +Y)
J_BALL     = np.array([0.112, -0.062, 0.034])  # metacarpal pad / toe hinge
J_TOE_TIP  = np.array([0.112, -0.135, 0.016])  # front of paw (sole sits on Z=0)

q = Quads()

# 1. Chest / front ribcage along Y (16 vertices around: 0=top spine, 1..7=+X left, 8=belly, 9..15=-X right)
# 8 stations along Y; the 3x3 shoulder hole sits low on the left side (cols k in {4,5,6}, rows 2..5),
# keeping a full belly strip (k=7..8..9) running cleanly under the hole.
trunk_specs = [
    # (y,     z_mid, rx,    rz_top, rz_bot, reg)
    (-0.220,  0.435, 0.068, 0.095,  0.088,  "chest"),
    (-0.180,  0.440, 0.090, 0.118,  0.114,  "chest"),
    (-0.135,  0.445, 0.102, 0.132,  0.130,  "chest"),   # hole front edge (row 2)
    (-0.090,  0.448, 0.106, 0.138,  0.135,  "chest"),   # hole mid 1 (row 3)
    (-0.045,  0.445, 0.106, 0.135,  0.132,  "chest"),   # hole mid 2 (row 4)
    ( 0.000,  0.440, 0.104, 0.128,  0.124,  "ribcage"), # hole back edge (row 5)
    ( 0.065,  0.438, 0.098, 0.118,  0.108,  "ribcage"),
    ( 0.135,  0.440, 0.092, 0.110,  0.092,  "ribcage"),
]

def trunk_ring_pts(y, z_mid, rx, rz_top, rz_bot):
    pts = []
    for k in range(16):
        ang = k * (2.0 * math.pi / 16.0)
        sx = math.sin(ang)
        sz = math.cos(ang)
        rx_k = rx * (0.94 + 0.06 * max(0.0, sz))
        rz_k = rz_top if sz >= 0.0 else rz_bot
        pts.append((rx_k * sx, y, z_mid + rz_k * sz))
    return pts

t_rings = []
for r_idx, (y, zm, rx, rzt, rzb, reg) in enumerate(trunk_specs):
    cur = q.add(trunk_ring_pts(y, zm, rx, rzt, rzb))
    if r_idx == 0:
        q.cap(cur, 4, "chest", lift=lambda p, k: p + np.array([0.0, -0.025 * k, 0.0]))
    else:
        prev = t_rings[-1]
        for k in range(16):
            # Skip 3x3 shoulder hole low on left side: rows 2->3, 3->4, 4->5 and cols k in {4, 5, 6}
            if r_idx in (3, 4, 5) and k in (4, 5, 6):
                continue
            j = (k + 1) % 16
            q.face((prev[k], prev[j], cur[j], cur[k]), reg)
    t_rings.append(cur)

q.cap(t_rings[-1], 4, "ribcage", lift=lambda p, k: p + np.array([0.0, 0.022 * k, 0.0]))

# 2. 12-vertex border of the 3x3 left shoulder hole (k in 4..7, rows 2..5):
#   idx 0..3 : top (k=4, rows 2->5, front->back)
#   idx 3..6 : back (row=5, k=4->7, top->bottom)
#   idx 6..9 : bottom (k=7, rows 5->2, back->front)
#   idx 9..0 : front (row=2, k=7->4, bottom->top)
hole_border = [
    t_rings[2][4], t_rings[3][4], t_rings[4][4], t_rings[5][4],
    t_rings[5][5], t_rings[5][6], t_rings[5][7],
    t_rings[4][7], t_rings[3][7], t_rings[2][7],
    t_rings[2][6], t_rings[2][5],
]

# Exact index alignment from hole_border down the leg (ZERO twist):
#   top-of-hole (idx 0..3) -> OUTER (+X) side of leg
#   back-of-hole (idx 3..6) -> BACK (+Y) side of leg (and SOLE -Z on the forward paw!)
#   bottom-of-hole (idx 6..9) -> INNER (-X, chest) side of leg
#   front-of-hole (idx 9..0) -> FRONT (-Y) side of leg (and INSTEP +Z on the forward paw!)
RING_ANGS = [((k - 1.5) * (2.0 * math.pi / 12.0)) for k in range(12)]

def unit(v):
    v = np.asarray(v, dtype=float)
    return v / np.linalg.norm(v)

def make_limb_ring(center, axis_down, back_hint, r_side, r_fb, olecranon=0.0, flat_sole=False):
    """Build 12 points around `axis_down`, aligned with hole_border's vertex order."""
    d = unit(axis_down)
    b = np.asarray(back_hint, dtype=float)
    b = b - np.dot(b, d) * d
    b = unit(b)
    out = unit(np.cross(d, b))  # (+1, 0, 0) when d=(0,0,-1), b=(0,1,0) OR d=(0,-1,0), b=(0,0,-1)
    pts = []
    for k, a in enumerate(RING_ANGS):
        co = math.cos(a)
        si = math.sin(a)
        extra_b = olecranon * max(0.0, si) ** 2
        p = np.asarray(center, dtype=float) + out * (r_side * co) + b * (r_fb * si + extra_b)
        if flat_sole:
            # Explicit flat paw sole at Z=0 on bottom vertices (k in 4,5) and lifted side-walls
            # so consecutive rings never collapse onto one line (zero sliver triangles).
            if k in (4, 5):
                p[2] = 0.0
            elif k in (3, 6):
                p[2] = max(0.006, p[2])
            else:
                p[2] = max(0.012, p[2])
        pts.append(tuple(p))
    return pts

def back_for_dir(d):
    """Carry the 'back' (+Y on leg -> -Z sole on paw) cleanly around the wrist/paw bend."""
    return unit(np.array([0.0, -d[2], d[1]]))

d_hum  = unit(J_ELBOW   - J_SHOULDER)
d_fore = unit(J_WRIST   - J_ELBOW)
d_past = unit(J_BALL    - J_WRIST)
d_paw  = unit(J_TOE_TIP - J_BALL)

# Smooth turn out of the low-flank shoulder hole (+X/-Z) into the humerus (back-and-down):
# Keep ring 1 well clear of the ribcage wall (~35 mm outward/downward) so armpit never steps upward.
d_sh1 = unit(np.array([0.32, 0.25, -0.91]))
d_sh2 = unit(np.array([0.14, 0.38, -0.91]))

leg_stations = [
    # 2 shoulder rings leaving the chest hole smoothly into the humerus (~30-35 mm apart)
    (np.array([0.128, -0.068, 0.362]),               d_sh1,  (0, 1, 0), 0.032, 0.046, 0.0,   False, "shoulder"),
    (np.array([0.121, -0.052, 0.334]),               d_sh2,  (0, 1, 0), 0.031, 0.041, 0.0,   False, "upper_arm"),
    # Elbow: 3 closed rings spaced 32 mm apart so +80 deg flexion (+38 deg rest = 118 deg) stays smooth
    (J_ELBOW - d_hum  * 0.032,                       d_hum,  (0, 1, 0), 0.030, 0.036, 0.002, False, "elbow"),
    (J_ELBOW,                                        unit(d_hum + d_fore), (0, 1, 0), 0.029, 0.035, 0.006, False, "elbow"),
    (J_ELBOW + d_fore * 0.032,                       d_fore, (0, 1, 0), 0.027, 0.032, 0.002, False, "elbow"),
    # Forearm: 3 even rings tapering gently to wrist
    (J_ELBOW + d_fore * 0.068,                       d_fore, (0, 1, 0), 0.024, 0.029, 0.0,   False, "forearm"),
    (J_ELBOW + d_fore * 0.102,                       d_fore, (0, 1, 0), 0.022, 0.026, 0.0,   False, "forearm"),
    (J_ELBOW + d_fore * 0.130,                       d_fore, (0, 1, 0), 0.021, 0.024, 0.0,   False, "forearm"),
    # Wrist / carpus: 3 closed rings (24 mm spacing so -85 deg backward bend never pinches)
    (J_WRIST - d_fore * 0.024,                       d_fore, back_for_dir(d_fore), 0.021, 0.024, 0.001, False, "wrist"),
    (J_WRIST,                                        unit(d_fore + d_past), back_for_dir(unit(d_fore + d_past)), 0.020, 0.023, 0.004, False, "wrist"),
    (J_WRIST + d_past * 0.024,                       d_past, back_for_dir(d_past), 0.020, 0.022, 0.001, False, "wrist"),
    # Mid pastern
    (J_WRIST + d_past * 0.052,                       d_past, back_for_dir(d_past), 0.020, 0.021, 0.0,   False, "pastern"),
    # Paw ball / toe hinge: 3 rings turning smoothly onto Z=0 flat sole
    (J_BALL - d_past * 0.014,                        unit(d_past * 0.75 + d_paw * 0.25), back_for_dir(unit(d_past * 0.75 + d_paw * 0.25)), 0.023, 0.019, 0.0, False, "paw"),
    (np.array([0.112, -0.078, 0.022]),               unit(d_past * 0.35 + d_paw * 0.65), back_for_dir(unit(d_past * 0.35 + d_paw * 0.65)), 0.026, 0.018, 0.0, True,  "paw"),
    (np.array([0.112, -0.098, 0.019]),               d_paw,  back_for_dir(d_paw), 0.027, 0.017, 0.0, True,  "paw"),
    (np.array([0.112, -0.118, 0.017]),               d_paw,  back_for_dir(d_paw), 0.025, 0.015, 0.0, True,  "paw"),
    (np.array([0.112, -0.136, 0.015]),               d_paw,  back_for_dir(d_paw), 0.021, 0.012, 0.0, True,  "paw"),
]

leg_rings = [hole_border]
prev = hole_border
for pos, ax, bh, rs, rfb, olec, fsole, reg in leg_stations:
    pts = make_limb_ring(pos, ax, bh, rs, rfb, olecranon=olec, flat_sole=fsole)
    cur = q.add(pts)
    q.bridge(prev, cur, reg)
    prev = cur
    leg_rings.append(cur)

# Cap toe tip with 3x3 quad grid; lift forward along -Y, keeping bottom vertices above or on Z=0
q.cap(prev, 3, "paw", lift=lambda p, k: np.array([p[0], p[1] - 0.010 * k, max(0.0, p[2])]))

obj = q.object("QuadrupedFrontLeg")

# 4. Vertex colors (warm tawny fur, darker back saddle, lighter chest/paws, dark pads)
def lin(h):
    h = h.lstrip("#")
    vals = [int(h[i:i+2], 16) / 255.0 for i in (0, 2, 4)]
    return tuple(c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4 for c in vals) + (1.0,)

c_coat   = lin("#a6764c")
c_saddle = lin("#6d4c33")
c_belly  = lin("#dfc5a5")
c_paw    = lin("#d8be9e")
c_pad    = lin("#2e2624")

me = obj.data
col = me.color_attributes.new("Col", "FLOAT_COLOR", "CORNER")
reg_attr = me.attributes["region"]
reg_names = json.loads(obj["trino_regions"])
for poly in me.polygons:
    rn = reg_names[reg_attr.data[poly.index].value]
    c = c_coat
    if rn in ("chest", "ribcage"):
        if poly.normal.z > 0.55:
            c = c_saddle
        elif poly.normal.z < -0.45:
            c = c_belly
    elif rn == "paw":
        c = c_pad if poly.center.z < 0.004 else c_paw
    elif rn == "pastern":
        c = c_paw
    for li in poly.loop_indices:
        col.data[li].color = c

# 5. Build Quadruped Armature (non-humanoid joint names matching quadruped anatomy)
arm_data = bpy.data.armatures.new("QuadrupedRig")
arm_obj = bpy.data.objects.new("QuadrupedRig", arm_data)
bpy.context.scene.collection.objects.link(arm_obj)
bpy.context.view_layer.objects.active = arm_obj
bpy.ops.object.mode_set(mode="EDIT")

def add_bone(name, head, tail, parent=None):
    b = arm_data.edit_bones.new(name)
    b.head = Vector(head)
    b.tail = Vector(tail)
    if parent:
        b.parent = arm_data.edit_bones[parent]
    return b

add_bone("chest",       (0.0, 0.05, 0.44), (0.0, -0.18, 0.44))
add_bone("scapula_l",   J_SCAPULA,  J_SHOULDER, "chest")
add_bone("upper_arm_l", J_SHOULDER, J_ELBOW,    "scapula_l")
add_bone("forearm_l",   J_ELBOW,    J_WRIST,    "upper_arm_l")
add_bone("pastern_l",   J_WRIST,    J_BALL,     "forearm_l")
add_bone("paw_l",       J_BALL,     J_TOE_TIP,  "pastern_l")

bpy.ops.object.mode_set(mode="OBJECT")
obj.parent = arm_obj
mod = obj.modifiers.new("Armature", "ARMATURE")
mod.object = arm_obj

# 6. Ring-based smooth weights (<= 2 weights per vertex, normalized)
vgs = {b.name: obj.vertex_groups.new(name=b.name) for b in arm_data.bones}

leg_schedule = [
    {"chest": 0.50, "scapula_l": 0.50},                       # 0 hole_border
    {"chest": 0.25, "scapula_l": 0.60, "upper_arm_l": 0.15},  # 1 shoulder 1
    {"scapula_l": 0.45, "upper_arm_l": 0.55},                 # 2 shoulder 2 (upper_arm)
    {"scapula_l": 0.10, "upper_arm_l": 0.72, "forearm_l": 0.18},  # 3 elbow pre
    {"upper_arm_l": 0.50, "forearm_l": 0.50},                 # 4 elbow on
    {"upper_arm_l": 0.22, "forearm_l": 0.78},                 # 5 elbow post
    {"upper_arm_l": 0.05, "forearm_l": 0.95},                 # 6 forearm 1 (smooth tail of elbow blend)
    {"forearm_l": 1.0},                                       # 7 forearm 2
    {"forearm_l": 1.0},                                       # 8 forearm 3
    {"forearm_l": 0.75, "pastern_l": 0.25},                   # 9 wrist pre
    {"forearm_l": 0.50, "pastern_l": 0.50},                   # 10 wrist on
    {"forearm_l": 0.25, "pastern_l": 0.75},                   # 11 wrist post
    {"pastern_l": 1.0},                                       # 12 mid pastern
    {"pastern_l": 0.80, "paw_l": 0.20},                       # 13 ball pre
    {"pastern_l": 0.50, "paw_l": 0.50},                       # 14 ball on
    {"pastern_l": 0.20, "paw_l": 0.80},                       # 15 ball post
    {"paw_l": 1.0},                                           # 16 mid toes
    {"paw_l": 1.0},                                           # 17 tip ring
]

ring_w = {}
# One ribcage ring around the shoulder hole shares a light scapula blend so scapula motion glides
# along the flank instead of folding the hole's back edge into the rigid chest.
for r_i in (1, 2, 3, 4, 5, 6):
    for k_i in (2, 3, 4, 5, 6, 7, 8):
        vi = t_rings[r_i][k_i]
        if vi not in hole_border:
            ring_w[vi] = {"chest": 0.72, "scapula_l": 0.28}

for r, w in zip(leg_rings, leg_schedule):
    for vi in r:
        ring_w[vi] = w

for vi, v in enumerate(me.vertices):
    if vi in ring_w:
        w = ring_w[vi]
    elif v.co.z < 0.04 and v.co.x > 0.05:
        w = {"paw_l": 1.0}
    else:
        w = {"chest": 1.0}
    s = sum(w.values())
    for bn, wv in w.items():
        vgs[bn].add([vi], wv / s, "REPLACE")

bpy.context.view_layer.update()

# 7. Run Blender checks (quad_report, topo_check with uneven=True, ground)
qrep = ns["quad_report"](obj)
tchk_default = ns["topo_check"](obj, profile="bends")
tchk_uneven  = ns["topo_check"](obj, profile="bends", plan={"uneven": True})
gnd = ns["ground"](obj)

# 8. Export GLB (tested against docs/art/trials/scripts/quadruped.rom.ron with `model bend --range`)
exp = ns["export_glb"]([arm_obj.name], OUT_GLB, animations=False, nla=False)

# 9. Render 4-side QA pictures (left outer, front chest, back rib, 3/4) + wireframe
scratch = os.path.join(REPO, "target", "trials", "trial_b_shots")
os.makedirs(scratch, exist_ok=True)
bbox = [arm_obj.matrix_world @ Vector(c) for c in obj.bound_box]
center = sum(bbox, Vector()) / 8.0
span = max(max(v[i] for v in bbox) - min(v[i] for v in bbox) for i in range(3))
ortho = span * 1.18

ns["vertex_color_mode"](True)
bpy.context.scene.view_settings.view_transform = "Standard"

views = [
    ("left_outer",   90, 10),
    ("front_chest",   0, 10),
    ("back_rib",    180, 10),
    ("three_qtr",    42, 16),
]
tiles, labels = [], []
for vname, az, el in views:
    tiles.append(ns["shot"](os.path.join(scratch, f"{vname}.png"), az, el, center, ortho, res=400))
    labels.append(vname)

wire_obj = obj.copy()
wire_obj.data = obj.data.copy()
bpy.context.scene.collection.objects.link(wire_obj)
wcol = wire_obj.data.color_attributes["Col"]
for i in range(len(wcol.data)):
    wcol.data[i].color = (0.04, 0.04, 0.06, 1.0)
wm = wire_obj.modifiers.new("Wire", "WIREFRAME")
wm.thickness = 0.0012
wm.offset = 0.8
wm.use_replace = True
for vname, az, el in views:
    tiles.append(ns["shot"](os.path.join(scratch, f"{vname}_wire.png"), az, el, center, ortho, res=400))
    labels.append(vname + " wire")
bpy.data.objects.remove(wire_obj, do_unlink=True)

ns["sheet"](OUT_PNG, tiles, cols=4, labels=labels, title="Trial B — Quadruped Front Leg & Shoulder")

print("TRIAL_B_SUMMARY:", json.dumps({
    "seconds": round(time.time() - t0, 2),
    "quad_report": qrep,
    "topo_check_default_errs": [e["check"] + ": " + e["message"] for e in tchk_default["errors"]],
    "topo_check_uneven": tchk_uneven,
    "ground": gnd,
    "glb": OUT_GLB,
    "png": OUT_PNG,
}, indent=2))
