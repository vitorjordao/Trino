"""Trial A, Run 2: Independent fresh build of a left hand and forearm (5 fingers, PC tier)
oriented hanging vertically (-Z, palm facing inward -X, back +X, thumb forward -Y),
using Quads, _tube, reduce3, and cap. Not copied from Run 1.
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
OUT_GLB = sys.argv[sys.argv.index("--") + 2] if "--" in sys.argv and len(sys.argv) > sys.argv.index("--") + 2 else os.path.join(REPO, "target", "trials", "trial_a_run2.glb")
OUT_PNG = sys.argv[sys.argv.index("--") + 3] if "--" in sys.argv and len(sys.argv) > sys.argv.index("--") + 3 else os.path.join(REPO, "docs", "art", "trials", "trial_a_run2.png")

os.makedirs(os.path.dirname(OUT_GLB), exist_ok=True)
os.makedirs(os.path.dirname(OUT_PNG), exist_ok=True)

t0 = time.time()
bpy.ops.wm.read_factory_settings(use_empty=True)

ns = {}
for fn in ("body_tools.py", "topo_check.py", "qa_render.py", "trino_export.py"):
    exec(open(os.path.join(REPO, "tools", "blender", fn), encoding="utf-8").read(), ns)
Quads = ns["Quads"]
_tube = ns["_tube"]

sheet = json.load(open(os.path.join(REPO, "art", "lamplighter", "sheet.json"), encoding="utf-8"))
lm = sheet["landmarks"]
fore_len = float(np.linalg.norm(np.array(lm["wrist_l"]["point_m"]) - np.array(lm["elbow_l"]["point_m"])))
hand_len = float(np.linalg.norm(np.array(lm["fingertip_l"]["point_m"]) - np.array(lm["wrist_l"]["point_m"])))
palm_len = hand_len * 0.49
mid_len  = hand_len * 0.51

# Hanging left arm along -Z:
#   z_tip   = 0.005 (lowest vertex near z=0)
#   z_knuck = mid_len + 0.005
#   z_wrist = z_knuck + palm_len
#   z_elbow = z_wrist + fore_len
# Anatomical directions for left arm hanging at side:
#   +X = dorsal (back of hand)
#   -X = palmar (palm facing body)
#   -Y = radial (thumb / index side, forward)
#   +Y = ulnar (little finger side, backward)
Z_KNUCK = mid_len + 0.006
Z_WRIST = Z_KNUCK + palm_len
Z_ELBOW = Z_WRIST + fore_len

q = Quads()

def make_ring12(z, cx, cy, rx_back, rx_palm, ry, thenar=0.0, cup=0.0):
    """12-vertex ring around Z: 0..5 dorsal (+X, from -Y to +Y), 6..11 palmar (-X, from +Y to -Y)."""
    pts = []
    # Dorsal (+X): 6 pts from -Y to +Y
    for k in range(6):
        u = -1.0 + 2.0 * k / 5.0
        y = cy + ry * u
        arch = math.sqrt(max(0.06, 1.0 - 0.70 * u * u))
        x = cx + rx_back * arch + cup * (1.0 - u * u)
        pts.append((x, y, z))
    # Palmar (-X): 6 pts from +Y back to -Y
    for k in range(6):
        u = 1.0 - 2.0 * k / 5.0
        y = cy + ry * u
        arch = math.sqrt(max(0.06, 1.0 - 0.70 * u * u))
        pad = thenar * (max(0.0, -u) ** 1.1)
        x = cx - (rx_palm * arch + pad) + cup * (1.0 - u * u) * 0.35
        pts.append((x, y, z))
    return pts

def make_ring24(z_fn, cx, cy, rx_back, rx_palm, ry, cup=0.0, knuck_bump=0.0):
    """24-vertex ring around Z: 0..11 dorsal (+X, -Y..+Y), 12..23 palmar (-X, +Y..-Y)."""
    pts = []
    knuck_us = (-0.82, -0.27, 0.27, 0.82)
    for k in range(12):
        u = -1.0 + 2.0 * k / 11.0
        y = cy + ry * u
        arch = math.sqrt(max(0.08, 1.0 - 0.76 * u * u))
        bump = knuck_bump * sum(math.exp(-((u - ku) / 0.14) ** 2) for ku in knuck_us)
        x = cx + rx_back * arch + cup * (1.0 - u * u) + bump
        pts.append((x, y, z_fn(u)))
    for k in range(12):
        u = 1.0 - 2.0 * k / 11.0
        y = cy + ry * u
        arch = math.sqrt(max(0.08, 1.0 - 0.76 * u * u))
        x = cx - rx_palm * arch + cup * (1.0 - u * u) * 0.35
        pts.append((x, y, z_fn(u)))
    return pts

def bridge12(a, b, region, skip_radial=False):
    for k in range(12):
        if skip_radial and k == 11:
            continue
        j = (k + 1) % 12
        q.face((a[k], a[j], b[j], b[k]), region)

# 1. Forearm (6 smooth rings from elbow down to wrist for gradual density + anatomical brachioradialis taper)
fore_table = [
    # (z_frac_from_wrist, cx, cy, rx_b, rx_p, ry, reg)
    (1.00,  0.000,  0.000, 0.036, 0.036, 0.038, "forearm"),
    (0.84,  0.002, -0.003, 0.041, 0.040, 0.045, "forearm"),  # upper forearm muscle belly
    (0.64,  0.002, -0.002, 0.038, 0.037, 0.042, "forearm"),
    (0.44,  0.001, -0.001, 0.033, 0.032, 0.037, "forearm"),
    (0.25,  0.000,  0.000, 0.027, 0.026, 0.032, "forearm"),
    (0.11,  0.000,  0.000, 0.022, 0.021, 0.029, "forearm"),
]
r_list = []
for i, (zf, cx, cy, rxb, rxp, ry, reg) in enumerate(fore_table):
    z = Z_WRIST + zf * fore_len
    cur = q.add(make_ring12(z, cx, cy, rxb, rxp, ry))
    if i == 0:
        q.cap(cur, 3, "forearm", lift=lambda p, k: p + np.array([0.0, 0.0, 0.014 * k]))
    else:
        bridge12(r_list[-1], cur, reg)
    r_list.append(cur)

# 3 closed wrist rings (spaced 17mm apart for clean +/-70 deg bend)
wrist_rings = []
for dz, rxb, rxp, ry, th in (
    ( 0.017, 0.020, 0.020, 0.028, 0.000),
    ( 0.000, 0.019, 0.019, 0.028, 0.001),
    (-0.017, 0.019, 0.020, 0.033, 0.005),
):
    cur = q.add(make_ring12(Z_WRIST + dz, 0.0, 0.0, rxb, rxp, ry, thenar=th, cup=0.002))
    bridge12(r_list[-1], cur, "wrist")
    r_list.append(cur)
    wrist_rings.append(cur)

# 2. Palm: 2 rings with a 1x2 face hole on the radial (-Y) edge (11 -> 0) for the thumb
p_top = r_list[-1]
p_m1 = q.add(make_ring12(Z_WRIST - 0.034, 0.001, -0.002, 0.018, 0.021, 0.038, thenar=0.012, cup=0.004))
bridge12(p_top, p_m1, "palm", skip_radial=True)

p_m2 = q.add(make_ring12(Z_WRIST - 0.052, 0.001, -0.001, 0.017, 0.019, 0.042, thenar=0.010, cup=0.005))
bridge12(p_m1, p_m2, "palm", skip_radial=True)

p_pre = q.add(make_ring12(Z_WRIST - 0.066, 0.001, 0.000, 0.016, 0.016, 0.044, thenar=0.004, cup=0.005))
bridge12(p_m2, p_pre, "palm", skip_radial=False)

# 3. Expand 5 back + 5 palm -> 11 back + 11 palm via 3x reduce3 on each side
def knuck_z(u, z_base):
    # Arc: middle (u ~ -0.2) reaches lowest; little (u = +1) sits higher
    return z_base - 0.006 * (1.0 - ((u + 0.22) / 1.22) ** 2) + 0.005 * max(0.0, u)

kn_a = q.add(make_ring24(lambda u: knuck_z(u, Z_KNUCK + 0.010), 0.001, 0.0, 0.014, 0.014, 0.045, cup=0.004, knuck_bump=0.0025))

# Dorsal (0..5 -> 0..11)
q.reduce3((p_pre[0], p_pre[1]), (kn_a[0], kn_a[1], kn_a[2], kn_a[3]), "palm")
q.face((p_pre[1], p_pre[2], kn_a[4], kn_a[3]), "palm")
q.reduce3((p_pre[2], p_pre[3]), (kn_a[4], kn_a[5], kn_a[6], kn_a[7]), "palm")
q.face((p_pre[3], p_pre[4], kn_a[8], kn_a[7]), "palm")
q.reduce3((p_pre[4], p_pre[5]), (kn_a[8], kn_a[9], kn_a[10], kn_a[11]), "palm")
# Ulnar side
q.face((p_pre[5], p_pre[6], kn_a[12], kn_a[11]), "palm")
# Palmar (6..11 -> 12..23)
q.reduce3((p_pre[6], p_pre[7]), (kn_a[12], kn_a[13], kn_a[14], kn_a[15]), "palm")
q.face((p_pre[7], p_pre[8], kn_a[16], kn_a[15]), "palm")
q.reduce3((p_pre[8], p_pre[9]), (kn_a[16], kn_a[17], kn_a[18], kn_a[19]), "palm")
q.face((p_pre[9], p_pre[10], kn_a[20], kn_a[19]), "palm")
q.reduce3((p_pre[10], p_pre[11]), (kn_a[20], kn_a[21], kn_a[22], kn_a[23]), "palm")
# Radial side
q.face((p_pre[11], p_pre[0], kn_a[0], kn_a[23]), "palm")

# Knuckle border ring (24 verts) + 3 web quads
kn_b = q.add(make_ring24(lambda u: knuck_z(u, Z_KNUCK), 0.000, 0.0, 0.011, 0.011, 0.045, cup=0.003, knuck_bump=0.0018))
q.bridge(kn_a, kn_b, "palm")

for a, b, c, d in ((2, 3, 20, 21), (5, 6, 17, 18), (8, 9, 14, 15)):
    q.face((kn_b[a], kn_b[b], kn_b[c], kn_b[d]), "web")

# 4. Build 4 fingers using _tube (6-sided, 3 rings at MCP, PIP, DIP, natural 6 deg curl toward palm -X)
def make_digit_tube(base_ring, region, length, r_base, r_tip, splay_deg, curl_deg=6.0):
    base_pts = np.array([q.v[i] for i in base_ring])
    origin = base_pts.mean(axis=0)
    sp = math.radians(splay_deg)
    # Finger goes down -Z, splays in Y, curls toward palm -X
    down0 = np.array([0.0, math.sin(sp), -math.cos(sp)])
    palm_n = np.array([-1.0, 0.0, 0.0])  # direction fingers curl toward

    def fdir(rad):
        v = down0 * math.cos(rad) + palm_n * math.sin(rad)
        return v / np.linalg.norm(v)

    l1, l2, l3 = length * 0.46, length * 0.30, length * 0.24
    c1, c2, c3 = math.radians(curl_deg), math.radians(curl_deg * 2.1), math.radians(curl_deg * 3.2)

    j_mcp = origin + down0 * (l1 * 0.27)
    j_pip = j_mcp + fdir(c1) * (l1 * 0.73)
    j_dip = j_pip + fdir(c2) * l2
    j_tip = j_dip + fdir(c3) * l3

    def rad(t):
        return r_base * (1.0 - t) + r_tip * t

    d_mcp, d_pip, d_dip = l1 * 0.23, l2 * 0.31, l3 * 0.32
    # Depth direction for _tube: dorsal +X so vertex alignment stays consistent through the curl
    depth_dir = (1.0, 0.0, 0.0)
    stations = [
        # MCP on, MCP after, mid proximal
        (j_mcp,                          fdir(c1 * 0.5), rad(0.06), rad(0.06) * 0.90, region, depth_dir),
        (j_mcp + fdir(c1) * d_mcp,       fdir(c1),       rad(0.16), rad(0.16) * 0.88, region, depth_dir),
        (j_mcp + fdir(c1) * (l1 * 0.46), fdir(c1),       rad(0.30), rad(0.30) * 0.86, region, depth_dir),
        # PIP 3 rings
        (j_pip - fdir(c1) * d_pip,       fdir(c1),       rad(0.42), rad(0.42) * 0.86, region, depth_dir),
        (j_pip,                          fdir((c1+c2)/2),rad(0.46), rad(0.46) * 0.90, region, depth_dir),
        (j_pip + fdir(c2) * d_pip,       fdir(c2),       rad(0.50), rad(0.50) * 0.84, region, depth_dir),
        # DIP 3 rings
        (j_dip - fdir(c2) * d_dip,       fdir(c2),       rad(0.72), rad(0.72) * 0.84, region, depth_dir),
        (j_dip,                          fdir((c2+c3)/2),rad(0.76), rad(0.76) * 0.86, region, depth_dir),
        (j_dip + fdir(c3) * d_dip,       fdir(c3),       rad(0.80), rad(0.80) * 0.80, region, depth_dir),
        # Tip taper + end ring
        (j_tip - fdir(c3) * (r_tip * 0.55), fdir(c3),    r_tip * 0.78, r_tip * 0.65,  region, depth_dir),
    ]
    rings = [base_ring] + _tube(q, base_ring, stations, region)
    q.cap(rings[-1], 2, region, lift=lambda p, k: p + fdir(c3) * (r_tip * 0.65 * k))
    return {"joints": [j_mcp, j_pip, j_dip, j_tip], "rings": rings}

f_specs = {
    "index":  ([kn_b[0], kn_b[1], kn_b[2], kn_b[21], kn_b[22], kn_b[23]], mid_len * 0.91, 0.0094, 0.0062, -4.5),
    "middle": ([kn_b[3], kn_b[4], kn_b[5], kn_b[18], kn_b[19], kn_b[20]], mid_len * 1.00, 0.0096, 0.0064, -0.5),
    "ring":   ([kn_b[6], kn_b[7], kn_b[8], kn_b[15], kn_b[16], kn_b[17]], mid_len * 0.92, 0.0090, 0.0059,  3.5),
    "little": ([kn_b[9], kn_b[10], kn_b[11], kn_b[12], kn_b[13], kn_b[14]], mid_len * 0.74, 0.0079, 0.0051, 8.0),
}
fingers = {}
for fn, (br, fl, rb, rt, sp) in f_specs.items():
    fingers[fn] = make_digit_tube(br, fn, fl, rb, rt, sp, curl_deg=6.0)

# 5. Build Thumb from the 1x2 radial hole, opposing slightly across the palm (-X, -Y, -Z)
thumb_hole = [p_top[11], p_top[0], p_m1[0], p_m2[0], p_m2[11], p_m1[11]]
th_origin = np.array([q.v[i] for i in thumb_hole]).mean(axis=0)

# Natural opposable thumb: points forward (-Y), down (-Z), and forward-inward toward palm (-X)
# Nail faces sideways (-Y/+X); curls inward across the palm (+Y, -X)
th_axis0 = np.array([-0.32, -0.68, -0.66])
th_axis0 /= np.linalg.norm(th_axis0)
th_curl_to = np.array([-0.68, 0.72, -0.14])  # curls across the palm!
th_curl_to = th_curl_to - np.dot(th_curl_to, th_axis0) * th_axis0
th_curl_to /= np.linalg.norm(th_curl_to)
th_nail_dir = tuple(-th_curl_to)

def th_dir(rad):
    v = th_axis0 * math.cos(rad) + th_curl_to * math.sin(rad)
    return v / np.linalg.norm(v)

lt1, lt2, lt3 = 0.036, 0.031, 0.025
tc1, tc2, tc3 = math.radians(8.0), math.radians(17.0), math.radians(26.0)
j_t0 = th_origin - th_axis0 * 0.004
j_t1 = j_t0 + th_dir(tc1) * lt1
j_t2 = j_t1 + th_dir(tc2) * lt2
j_t3 = j_t2 + th_dir(tc3) * lt3

th_stations = [
    # Thick rounded thenar/metacarpal base
    (j_t0 + th_dir(tc1) * (lt1 * 0.42), th_dir(tc1),          0.0175, 0.0155, "thumb", th_nail_dir),
    # MCP 3 rings
    (j_t1 - th_dir(tc1) * 0.0075,       th_dir(tc1),          0.0135, 0.0120, "thumb", th_nail_dir),
    (j_t1,                              th_dir((tc1+tc2)/2),  0.0122, 0.0110, "thumb", th_nail_dir),
    (j_t1 + th_dir(tc2) * 0.0075,       th_dir(tc2),          0.0112, 0.0102, "thumb", th_nail_dir),
    # IP 3 rings
    (j_t2 - th_dir(tc2) * 0.0065,       th_dir(tc2),          0.0102, 0.0092, "thumb", th_nail_dir),
    (j_t2,                              th_dir((tc2+tc3)/2),  0.0096, 0.0086, "thumb", th_nail_dir),
    (j_t2 + th_dir(tc3) * 0.0065,       th_dir(tc3),          0.0090, 0.0080, "thumb", th_nail_dir),
    # Tip ring
    (j_t3 - th_dir(tc3) * 0.0045,       th_dir(tc3),          0.0076, 0.0066, "thumb", th_nail_dir),
]
thumb_rings = [thumb_hole] + _tube(q, thumb_hole, th_stations, "thumb")
q.cap(thumb_rings[-1], 2, "thumb", lift=lambda p, k: p + th_dir(tc3) * (0.0055 * k))

obj = q.object("LeftHandForearmRun2")

# Paint vertex colors (sheet.json palette: skin #dea884, shaded palm #c88f6e, cuff #263d4a + gold trim #de983e)
def lin(hex_s):
    h = hex_s.lstrip("#")
    vals = [int(h[i:i+2], 16) / 255.0 for i in (0, 2, 4)]
    return tuple(c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4 for c in vals) + (1.0,)

c_skin = lin("#dea884")
c_palm = lin("#c99170")
c_coat = lin("#263d4a")
c_cuff = lin("#de983e")

me = obj.data
col = me.color_attributes.new("Col", "FLOAT_COLOR", "CORNER")
reg_attr = me.attributes["region"]
reg_names = json.loads(obj["trino_regions"])
for poly in me.polygons:
    rn = reg_names[reg_attr.data[poly.index].value]
    c = c_skin
    if rn == "forearm":
        if poly.center.z > Z_WRIST + fore_len * 0.68:
            c = c_coat
        elif poly.center.z > Z_WRIST + fore_len * 0.60:
            c = c_cuff
    elif rn in ("palm", "web") and poly.normal.x < -0.2:
        c = c_palm
    for li in poly.loop_indices:
        col.data[li].color = c

# 6. Build Armature (VRM 1.0 leftLowerArm, leftHand, 15 finger bones)
arm_data = bpy.data.armatures.new("LeftArmRig2")
arm_obj = bpy.data.objects.new("LeftArmRig2", arm_data)
bpy.context.scene.collection.objects.link(arm_obj)
bpy.context.view_layer.objects.active = arm_obj
bpy.ops.object.mode_set(mode="EDIT")

def bone(name, head, tail, parent=None):
    b = arm_data.edit_bones.new(name)
    b.head = Vector(head)
    b.tail = Vector(tail)
    if parent:
        b.parent = arm_data.edit_bones[parent]
    return b

bone("leftLowerArm", (0.0, 0.0, Z_ELBOW), (0.0, 0.0, Z_WRIST))
bone("leftHand",     (0.0, 0.0, Z_WRIST), (0.0, 0.0, Z_KNUCK), "leftLowerArm")

bone("leftThumbMetacarpal", j_t0, j_t1, "leftHand")
bone("leftThumbProximal",   j_t1, j_t2, "leftThumbMetacarpal")
bone("leftThumbDistal",     j_t2, j_t3, "leftThumbProximal")

vrm_f = {
    "index":  ("leftIndexProximal",  "leftIndexIntermediate",  "leftIndexDistal"),
    "middle": ("leftMiddleProximal", "leftMiddleIntermediate", "leftMiddleDistal"),
    "ring":   ("leftRingProximal",   "leftRingIntermediate",   "leftRingDistal"),
    "little": ("leftLittleProximal", "leftLittleIntermediate", "leftLittleDistal"),
}
for fn, (b1, b2, b3) in vrm_f.items():
    js = fingers[fn]["joints"]
    bone(b1, js[0], js[1], "leftHand")
    bone(b2, js[1], js[2], b1)
    bone(b3, js[2], js[3], b2)

bpy.ops.object.mode_set(mode="OBJECT")
obj.parent = arm_obj
mod = obj.modifiers.new("Armature", "ARMATURE")
mod.object = arm_obj

# 7. Ring-based smooth weights (every vertex <= 2 weights, normalized)
vgs = {b.name: obj.vertex_groups.new(name=b.name) for b in arm_data.bones}
ring_w = {}

for fn, (b1, b2, b3) in vrm_f.items():
    sched = [
        {"leftHand": 1.0},
        {"leftHand": 0.65, b1: 0.35},
        {"leftHand": 0.25, b1: 0.75},
        {b1: 1.0},
        {b1: 0.75, b2: 0.25},
        {b1: 0.50, b2: 0.50},
        {b1: 0.25, b2: 0.75},
        {b2: 0.75, b3: 0.25},
        {b2: 0.50, b3: 0.50},
        {b2: 0.25, b3: 0.75},
        {b3: 1.0},
    ]
    for r, w in zip(fingers[fn]["rings"], sched):
        for vi in r:
            ring_w[vi] = w

th_sched = [
    {"leftHand": 1.0},
    {"leftHand": 0.40, "leftThumbMetacarpal": 0.60},
    {"leftThumbMetacarpal": 0.80, "leftThumbProximal": 0.20},
    {"leftThumbMetacarpal": 0.50, "leftThumbProximal": 0.50},
    {"leftThumbMetacarpal": 0.20, "leftThumbProximal": 0.80},
    {"leftThumbProximal": 0.80, "leftThumbDistal": 0.20},
    {"leftThumbProximal": 0.50, "leftThumbDistal": 0.50},
    {"leftThumbProximal": 0.20, "leftThumbDistal": 0.80},
    {"leftThumbDistal": 1.0},
]
for r, w in zip(thumb_rings, th_sched):
    for vi in r:
        ring_w[vi] = w

def smoothstep(t):
    t = max(0.0, min(1.0, t))
    return t * t * (3.0 - 2.0 * t)

for vi, v in enumerate(me.vertices):
    if vi in ring_w:
        w = ring_w[vi]
    else:
        band = 0.028
        if v.co.z >= Z_WRIST + band:
            w = {"leftLowerArm": 1.0}
        elif v.co.z <= Z_WRIST - band:
            w = {"leftHand": 1.0}
        else:
            t = smoothstep(((Z_WRIST + band) - v.co.z) / (2.0 * band))
            w = {"leftLowerArm": 1.0 - t, "leftHand": t}
    s = sum(w.values())
    for bn, wv in w.items():
        if wv > 1e-4:
            vgs[bn].add([vi], wv / s, "REPLACE")

bpy.context.view_layer.update()

qrep = ns["quad_report"](obj)
tchk = ns["topo_check"](obj, profile="bends")
ns["export_glb"]([arm_obj.name], OUT_GLB, animations=False, nla=False)

# 8. Render 4 sides (dorsal +X, palmar -X, thumb -Y, pinky +Y) shaded + wireframe
scratch = os.path.join(REPO, "target", "trials", "run2_shots")
os.makedirs(scratch, exist_ok=True)
bbox = [arm_obj.matrix_world @ Vector(c) for c in obj.bound_box]
center = sum(bbox, Vector()) / 8.0
span = max(max(v[i] for v in bbox) - min(v[i] for v in bbox) for i in range(3))
ortho = span * 1.15

ns["vertex_color_mode"](True)
bpy.context.scene.view_settings.view_transform = "Standard"

views = [
    ("dorsal_out",  90, 5),
    ("palmar_in",  -90, 5),
    ("thumb_front",  0, 5),
    ("pinky_back", 180, 5),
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
wm.thickness = 0.0009
wm.offset = 0.8
wm.use_replace = True
for vname, az, el in views:
    tiles.append(ns["shot"](os.path.join(scratch, f"{vname}_wire.png"), az, el, center, ortho, res=400))
    labels.append(vname + " wire")
bpy.data.objects.remove(wire_obj, do_unlink=True)

ns["sheet"](OUT_PNG, tiles, cols=4, labels=labels, title="Trial A Run 2 — Left Hand & Forearm")

print("TRIAL_A_RUN2_SUMMARY:", json.dumps({
    "seconds": round(time.time() - t0, 2),
    "quad_report": qrep,
    "topo_check": tchk,
    "glb": OUT_GLB,
    "png": OUT_PNG,
}, indent=2))
