"""Trial A, Run 1: Left hand and forearm (5 fingers, PC tier) built from scratch
using only Quads, bridges, reduce3, and cap (no body_tools.body/part/body_quads).
Dimensions from art/lamplighter/sheet.json; topology rules from character-art skill.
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
OUT_GLB = sys.argv[sys.argv.index("--") + 2] if "--" in sys.argv and len(sys.argv) > sys.argv.index("--") + 2 else os.path.join(REPO, "target", "trials", "trial_a_run1.glb")
OUT_PNG = sys.argv[sys.argv.index("--") + 3] if "--" in sys.argv and len(sys.argv) > sys.argv.index("--") + 3 else os.path.join(REPO, "docs", "art", "trials", "trial_a_run1.png")

os.makedirs(os.path.dirname(OUT_GLB), exist_ok=True)
os.makedirs(os.path.dirname(OUT_PNG), exist_ok=True)

t0 = time.time()
bpy.ops.wm.read_factory_settings(use_empty=True)

ns = {}
for fname in ("body_tools.py", "topo_check.py", "qa_render.py", "trino_export.py"):
    exec(open(os.path.join(REPO, "tools", "blender", fname), encoding="utf-8").read(), ns)
Quads = ns["Quads"]

# Read lamplighter sheet.json landmarks for forearm and hand length
sheet = json.load(open(os.path.join(REPO, "art", "lamplighter", "sheet.json"), encoding="utf-8"))
lm = sheet["landmarks"]
p_elbow = np.array(lm["elbow_l"]["point_m"], dtype=float)
p_wrist = np.array(lm["wrist_l"]["point_m"], dtype=float)
p_tip = np.array(lm["fingertip_l"]["point_m"], dtype=float)
L_FORE = float(np.linalg.norm(p_wrist - p_elbow))   # ~0.2505 m
L_HAND = float(np.linalg.norm(p_tip - p_wrist))     # ~0.1826 m
L_PALM = L_HAND * 0.50                              # hand.md: middle finger = palm
L_MID = L_HAND * 0.50

# Coordinate system (Blender Z-up, front = -Y):
# Left forearm along +X: elbow at x=0, wrist at x=L_FORE, palm/fingers out to +X.
# Back of hand = +Z (dorsal), Palm = -Z (volar), Thumb/Index side = -Y, Little side = +Y.
#
# 12-vertex ring layout around (+X):
#   0..5  : back (+Z), going from -Y (thumb side) to +Y (pinky side) [5 edges]
#   5..6  : pinky outer side (+Y) [1 edge]
#   6..11 : palm (-Z), going from +Y (pinky side) to -Y (thumb side) [5 edges]
#   11..0 : thumb outer side (-Y) [1 edge]

def ring12_pts(cx, cy, cz, ry, rz_top, rz_bot, thumb_bulge=0.0, arch=0.0):
    """Return 12 3D points matching the 5-back, 1-pinky, 5-palm, 1-thumb layout."""
    pts = []
    # Back (+Z): 6 vertices across u in [-1, 1] (from -Y to +Y)
    us = np.linspace(-1.0, 1.0, 6)
    for u in us:
        y = cy + ry * u
        # Rounded oval profile on top
        c = math.sqrt(max(0.05, 1.0 - 0.72 * u * u))
        z = cz + rz_top * c + arch * (1.0 - u * u)
        pts.append((cx, y, z))
    # Palm (-Z): 6 vertices across u in [1, -1] (from +Y to -Y)
    for u in us[::-1]:
        y = cy + ry * u
        c = math.sqrt(max(0.05, 1.0 - 0.72 * u * u))
        # Extra thickness on thumb side (u < 0)
        tb = thumb_bulge * max(0.0, -u) ** 1.2
        z = cz - (rz_bot * c + tb) + arch * (1.0 - u * u) * 0.4
        pts.append((cx, y, z))
    return pts

def ring24_pts(cx_fn, cy, cz, ry, rz_top, rz_bot, arch=0.0):
    """Return 24 3D points: 11 back edges (0..11), 1 pinky (11-12), 11 palm (12..23), 1 index (23-0)."""
    pts = []
    us = np.linspace(-1.0, 1.0, 12)
    for u in us:
        cx = cx_fn(u)
        y = cy + ry * u
        c = math.sqrt(max(0.08, 1.0 - 0.78 * u * u))
        z = cz + rz_top * c + arch * (1.0 - u * u)
        pts.append((cx, y, z))
    for u in us[::-1]:
        cx = cx_fn(u)
        y = cy + ry * u
        c = math.sqrt(max(0.08, 1.0 - 0.78 * u * u))
        z = cz - rz_bot * c + arch * (1.0 - u * u) * 0.4
        pts.append((cx, y, z))
    return pts

def add_ring_12_bridged(q, prev, pts, region, skip_thumb=False):
    cur = q.add(pts)
    n = 12
    for k in range(n):
        if skip_thumb and k == 11:
            continue
        j = (k + 1) % n
        # Outward winding: prev -> cur along +X, k -> j goes +Y on top (+Z).
        # Cross( (k->j)=+Y, (cur->prev)=-X ) = +Z (outward!)
        q.face((cur[k], cur[j], prev[j], prev[k]), region)
    return cur

q = Quads()

# 1. Forearm: elbow cap + 4 forearm twist rings + 3 wrist rings
# Stations from x=0 (elbow) to x=L_FORE (wrist)
forearm_specs = [
    # (x,      cy,     cz,     ry,    rz_top, rz_bot, bulge, arch, reg)
    (0.000,   0.000,  0.000,  0.042, 0.039,  0.039,  0.0,   0.0,  "forearm"),
    (0.045,   0.000,  0.000,  0.044, 0.040,  0.040,  0.0,   0.0,  "forearm"),
    (0.105,   0.000,  0.000,  0.040, 0.035,  0.035,  0.0,   0.0,  "forearm"),
    (0.165,   0.000,  0.000,  0.035, 0.029,  0.029,  0.0,   0.0,  "forearm"),
    (0.215,   0.000,  0.000,  0.031, 0.023,  0.023,  0.0,   0.0,  "forearm"),
    # 3 closed wrist rings (spaced wide enough to stay non-inverting at +/-70 deg)
    (L_FORE - 0.018, 0.0, 0.0, 0.029, 0.020, 0.020,  0.0,   0.0,  "wrist"),
    (L_FORE,         0.0, 0.0, 0.029, 0.019, 0.019,  0.0,   0.0,  "wrist"),
    (L_FORE + 0.018, 0.0, 0.0, 0.033, 0.019, 0.021,  0.004, 0.002,"wrist"),
]

rings_12 = []
for idx, (x, cy, cz, ry, rzt, rzb, bulge, arch, reg) in enumerate(forearm_specs):
    pts = ring12_pts(x, cy, cz, ry, rzt, rzb, bulge, arch)
    if idx == 0:
        r0 = q.add(pts)
        # Cap elbow end cleanly with 3x3 pure quad grid
        q.cap(r0, 3, "forearm", lift=lambda p, k: p + np.array([-0.014 * k, 0.0, 0.0]))
        rings_12.append(r0)
    else:
        rings_12.append(add_ring_12_bridged(q, rings_12[-1], pts, reg))

# 2. Palm: 2 rings before thumb hole ends, leaving a 1x2 face hole on edge (11 -> 0)
# Thumb hole spans between p_start -> p_mid -> p_end (2 rows, 1 column on thumb side)
p_start = rings_12[-1]  # L_FORE + 0.012 (wrist distal ring)
p_mid_pts = ring12_pts(L_FORE + 0.030, -0.002, -0.001, 0.037, 0.018, 0.021, thumb_bulge=0.009, arch=0.004)
p_end_pts = ring12_pts(L_FORE + 0.050, -0.002, -0.001, 0.041, 0.017, 0.019, thumb_bulge=0.008, arch=0.005)
p_pre_pts = ring12_pts(L_FORE + 0.064, -0.001,  0.000, 0.043, 0.016, 0.017, thumb_bulge=0.004, arch=0.005)

p_mid = add_ring_12_bridged(q, p_start, p_mid_pts, "palm", skip_thumb=True)
p_end = add_ring_12_bridged(q, p_mid,   p_end_pts, "palm", skip_thumb=True)
p_pre = add_ring_12_bridged(q, p_end,   p_pre_pts, "palm", skip_thumb=False)

# 3. Expand 12-vert palm (5 back + 5 palm) -> 24-vert knuckle base (11 back + 11 palm)
# using 3x Quads.reduce3 on back (cols 0, 2, 4) and 3x on palm (cols 0, 2, 4).
def knuckle_x(u, base_x):
    # Knuckles lie on an arc: middle (u ~ -0.18) furthest, little (u = +1) furthest back
    return base_x + 0.005 * (1.0 - ((u + 0.20) / 1.20) ** 2) - 0.004 * max(0.0, u)

kn0_pts = ring24_pts(lambda u: knuckle_x(u, L_FORE + 0.082), 0.0, 0.0, 0.045, 0.015, 0.015, arch=0.004)
kn0 = q.add(kn0_pts)

# Back expansion: p_pre[0..5] -> kn0[0..11]
# Col 0 (0-1) -> kn0[0..3] via reduce3
# Col 1 (1-2) -> kn0[3..4] plain quad
# Col 2 (2-3) -> kn0[4..7] via reduce3
# Col 3 (3-4) -> kn0[7..8] plain quad
# Col 4 (4-5) -> kn0[8..11] via reduce3
q.reduce3((p_pre[0], p_pre[1]), (kn0[0], kn0[1], kn0[2], kn0[3]), "palm")
q.face((kn0[3], kn0[4], p_pre[2], p_pre[1]), "palm")
q.reduce3((p_pre[2], p_pre[3]), (kn0[4], kn0[5], kn0[6], kn0[7]), "palm")
q.face((kn0[7], kn0[8], p_pre[4], p_pre[3]), "palm")
q.reduce3((p_pre[4], p_pre[5]), (kn0[8], kn0[9], kn0[10], kn0[11]), "palm")

# Pinky outer side: p_pre[5-6] -> kn0[11-12]
q.face((kn0[11], kn0[12], p_pre[6], p_pre[5]), "palm")

# Palm expansion: p_pre[6..11] -> kn0[12..23]
q.reduce3((p_pre[6], p_pre[7]), (kn0[12], kn0[13], kn0[14], kn0[15]), "palm")
q.face((kn0[15], kn0[16], p_pre[8], p_pre[7]), "palm")
q.reduce3((p_pre[8], p_pre[9]), (kn0[16], kn0[17], kn0[18], kn0[19]), "palm")
q.face((kn0[19], kn0[20], p_pre[10], p_pre[9]), "palm")
q.reduce3((p_pre[10], p_pre[11]), (kn0[20], kn0[21], kn0[22], kn0[23]), "palm")

# Index outer side: p_pre[11-0] -> kn0[23-0]
q.face((kn0[23], kn0[0], p_pre[0], p_pre[11]), "palm")

# One knuckle ring at the MCP arc so web corners sit cleanly past reduce3
kn1_pts = ring24_pts(lambda u: knuckle_x(u, L_FORE + L_PALM), 0.0, 0.0, 0.045, 0.011, 0.011, arch=0.003)
kn1 = q.add(kn1_pts)
q.bridge(kn1, kn0, "palm")

# 3 webs between the 4 fingers (1 quad each)
# Index:  [0, 1, 2, 21, 22, 23]   Web1: (2, 3, 20, 21)
# Middle: [3, 4, 5, 18, 19, 20]   Web2: (5, 6, 17, 18)
# Ring:   [6, 7, 8, 15, 16, 17]   Web3: (8, 9, 14, 15)
# Little: [9, 10, 11, 12, 13, 14]
for a, b, c, d in ((2, 3, 20, 21), (5, 6, 17, 18), (8, 9, 14, 15)):
    q.face((kn1[a], kn1[b], kn1[c], kn1[d]), "web")

# 4. Build the 4 fingers (6 vertices around, 3 rings at MCP, PIP, DIP, cap at tip)
def build_finger(base_ring, region, length, r_base, r_tip, yaw_deg, bend_deg=5.0):
    """Build a 6-sided finger from base_ring with 3 rings per joint (MCP, PIP, DIP)."""
    base_pts = np.array([q.v[i] for i in base_ring])
    origin = base_pts.mean(axis=0)
    # Local basis: axis along finger (yawed slightly), side_y, up_z
    yaw = math.radians(yaw_deg)
    fwd0 = np.array([math.cos(yaw), math.sin(yaw), 0.0])
    side0 = np.array([-math.sin(yaw), math.cos(yaw), 0.0])
    up0 = np.array([0.0, 0.0, 1.0])

    # Segment lengths: proximal 46%, intermediate 30%, distal 24%
    l1, l2, l3 = length * 0.46, length * 0.30, length * 0.24
    # Joint centers along curved finger (each joint bends by bend_deg toward -Z)
    b1 = math.radians(bend_deg)
    b2 = math.radians(bend_deg * 2.0)
    b3 = math.radians(bend_deg * 3.0)

    def dir_at(b):
        return fwd0 * math.cos(b) - up0 * math.sin(b)
    def up_at(b):
        return fwd0 * math.sin(b) + up0 * math.cos(b)

    j_mcp = origin + fwd0 * (l1 * 0.22)
    j_pip = j_mcp + dir_at(b1) * (l1 * 0.78)
    j_dip = j_pip + dir_at(b2) * l2
    j_tip = j_dip + dir_at(b3) * l3

    def lerp_r(t):
        return r_base * (1.0 - t) + r_tip * t

    d_mcp = l1 * 0.22
    d_pip = l2 * 0.28
    d_dip = l3 * 0.28

    stations = [
        # MCP: on & after (base_ring is before at kn1, 100% leftHand)
        (j_mcp,                               (0.0+b1)/2, lerp_r(0.06), lerp_r(0.06) * 0.92, 0.000),
        (j_mcp + dir_at(b1) * d_mcp,          b1,         lerp_r(0.15), lerp_r(0.15) * 0.90, 0.000),
        # Mid proximal
        (j_mcp + dir_at(b1) * (l1 * 0.44),    b1,         lerp_r(0.28), lerp_r(0.28) * 0.88, 0.000),
        # PIP: 3 rings (even spacing so inner crease never inverts at 95 deg)
        (j_pip - dir_at(b1) * d_pip,          b1,         lerp_r(0.42), lerp_r(0.42) * 0.88, 0.000),
        (j_pip,                               (b1+b2)/2,  lerp_r(0.46), lerp_r(0.46) * 0.92, 0.000),
        (j_pip + dir_at(b2) * d_pip,          b2,         lerp_r(0.50), lerp_r(0.50) * 0.86, 0.000),
        # DIP: 3 rings
        (j_dip - dir_at(b2) * d_dip,          b2,         lerp_r(0.72), lerp_r(0.72) * 0.86, 0.000),
        (j_dip,                               (b2+b3)/2,  lerp_r(0.76), lerp_r(0.76) * 0.88, 0.000),
        (j_dip + dir_at(b3) * d_dip,          b3,         lerp_r(0.80), lerp_r(0.80) * 0.84, 0.000),
        # Tip ring
        (j_tip - dir_at(b3) * (r_tip * 0.50), b3,         r_tip * 0.80, r_tip * 0.70,        0.000),
    ]

    # 6-vert finger cross-section matching base_ring order:
    # 0: (-Y, +Z), 1: (0, +Z), 2: (+Y, +Z), 3: (+Y, -Z), 4: (0, -Z), 5: (-Y, -Z)
    prof = [
        (-0.82,  0.72),
        ( 0.00,  1.02),
        ( 0.82,  0.72),
        ( 0.82, -0.72),
        ( 0.00, -1.00),
        (-0.82, -0.72),
    ]

    prev = base_ring
    rings = [base_ring]
    for pos, ang, ry, rz, skew in stations:
        d = dir_at(ang)
        u = up_at(ang)
        pts = []
        for k, (sy, sz) in enumerate(prof):
            # skew shifts dorsal (+Z) vertices slightly away from joint and palm (-Z) closer
            dx = skew * (1.0 if sz > 0 else -1.0)
            p = pos + side0 * (sy * ry) + u * (sz * rz) + d * dx
            pts.append(tuple(p))
        cur = q.add(pts)
        q.bridge(cur, prev, region)
        prev = cur
        rings.append(cur)

    # Cap fingertip with 2 quads (nx=2, ny=1 on 6-vert ring)
    tip_dir = dir_at(b3)
    q.cap(prev, 2, region, lift=lambda p, k: p + tip_dir * (r_tip * 0.65 * k))
    return {
        "joints": [j_mcp, j_pip, j_dip, j_tip],
        "rings": rings,
    }

finger_bases = {
    "index":  ([kn1[0], kn1[1], kn1[2], kn1[21], kn1[22], kn1[23]], L_MID * 0.90, 0.0092, 0.0062, -5.0),
    "middle": ([kn1[3], kn1[4], kn1[5], kn1[18], kn1[19], kn1[20]], L_MID * 1.00, 0.0095, 0.0065, -1.0),
    "ring":   ([kn1[6], kn1[7], kn1[8], kn1[15], kn1[16], kn1[17]], L_MID * 0.92, 0.0090, 0.0060,  3.5),
    "little": ([kn1[9], kn1[10], kn1[11], kn1[12], kn1[13], kn1[14]], L_MID * 0.74, 0.0078, 0.0052, 8.5),
}

finger_data = {}
for fname, (bring, flen, rb, rt, yaw) in finger_bases.items():
    finger_data[fname] = build_finger(bring, fname, flen, rb, rt, yaw, bend_deg=5.5)

# 5. Build the Thumb from the 1x2 face hole on the palm's -Y side
# Border of the hole: [p_start[11], p_start[0], p_mid[0], p_end[0], p_end[11], p_mid[11]]
# Check order around the hole looking from outside (-Y):
#   p_start[11] (-Z, wrist) -> p_start[0] (+Z, wrist) -> p_mid[0] (+Z, mid)
#   -> p_end[0] (+Z, distal) -> p_end[11] (-Z, distal) -> p_mid[11] (-Z, mid)
# Cross((p_start[11]->p_start[0])=+Z, (outward=-Y)) = +X; wait: let's match ring order to local frame!
thumb_border = [p_start[11], p_start[0], p_mid[0], p_end[0], p_end[11], p_mid[11]]
tb_pts = np.array([q.v[i] for i in thumb_border])
tb_center = tb_pts.mean(axis=0)

# Thumb points forward (-Y), outward (+X), and slightly palm-ward (-Z).
# Nail faces sideways (-Y/+Z), so thumb "up" (dorsal/nail) tilts ~55 deg toward -Y/+Z.
th_fwd = np.array([0.62, -0.74, -0.26])
th_fwd /= np.linalg.norm(th_fwd)
# Dorsal (nail) direction roughly perpendicular to th_fwd, biased toward +Z and -Y
th_up = np.array([-0.15, -0.45, 0.88])
th_up = th_up - np.dot(th_up, th_fwd) * th_fwd
th_up /= np.linalg.norm(th_up)
th_side = np.cross(th_up, th_fwd)
th_side /= np.linalg.norm(th_side)

# Match thumb_border vertices 0..5 to angles around (th_side, th_up) so bridge never twists!
rel = tb_pts - tb_center
border_angs = [math.atan2(np.dot(r, th_up), np.dot(r, th_side)) for r in rel]
# Compute unwrapped progression to keep exact vertex-to-vertex alignment
unwrapped = np.unwrap(border_angs)
th_turn = 1.0 if unwrapped[-1] > unwrapped[0] else -1.0
th_off = float(np.mean(unwrapped - th_turn * np.arange(6) * (2.0 * math.pi / 6.0)))

# Thumb joint positions: Metacarpal (CMC) -> Proximal (MCP) -> Distal (IP) -> Tip
l_tm, l_tp, l_td = 0.036, 0.032, 0.026
# Slight natural curl toward palm (+th_side / -th_up)
def th_dir(bend_rad):
    # Thumb curls toward palm (-Z, +Y) which is roughly -th_up
    return th_fwd * math.cos(bend_rad) - th_up * math.sin(bend_rad)
def th_u(bend_rad):
    return th_fwd * math.sin(bend_rad) + th_up * math.cos(bend_rad)

tb1 = math.radians(6.0)
tb2 = math.radians(13.0)
tb3 = math.radians(20.0)

j_th_cmc = tb_center - th_fwd * 0.005
j_th_mcp = j_th_cmc + th_dir(tb1) * l_tm
j_th_ip  = j_th_mcp + th_dir(tb2) * l_tp
j_th_tip = j_th_ip  + th_dir(tb3) * l_td

thumb_stations = [
    # Thick metacarpal base (thenar muscle)
    (j_th_cmc + th_dir(tb1) * (l_tm * 0.42), tb1, 0.0175, 0.0145),
    # MCP (3 rings)
    (j_th_mcp - th_dir(tb1) * 0.0065,        tb1, 0.0140, 0.0120),
    (j_th_mcp,                               (tb1+tb2)/2, 0.0125, 0.0110),
    (j_th_mcp + th_dir(tb2) * 0.0065,        tb2, 0.0115, 0.0102),
    # IP (3 rings)
    (j_th_ip  - th_dir(tb2) * 0.0055,        tb2, 0.0105, 0.0092),
    (j_th_ip,                                (tb2+tb3)/2, 0.0100, 0.0088),
    (j_th_ip  + th_dir(tb3) * 0.0055,        tb3, 0.0094, 0.0082),
    # Tip ring
    (j_th_tip - th_dir(tb3) * 0.0045,        tb3, 0.0080, 0.0068),
]

prev_th = thumb_border
thumb_rings = [thumb_border]
for pos, ang, ra, rb in thumb_stations:
    u = th_u(ang)
    pts = []
    for k in range(6):
        a = th_off + th_turn * k * (2.0 * math.pi / 6.0)
        p = pos + th_side * (ra * math.cos(a)) + u * (rb * math.sin(a))
        pts.append(tuple(p))
    cur = q.add(pts)
    q.bridge(prev_th, cur, "thumb")
    prev_th = cur
    thumb_rings.append(cur)

q.cap(prev_th, 2, "thumb", lift=lambda p, k: p + th_dir(tb3) * (0.0055 * k))

# Build Blender mesh object (closed manifold, Blender recalculates outward normals)
obj = q.object("LeftHandForearm")

# Vertex colors (linear sRGB from sheet.json skin #dea884, slightly darker in creases/palm)
def srgb_to_lin(c):
    c = c / 255.0
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4

skin_base = (srgb_to_lin(0xde), srgb_to_lin(0xa8), srgb_to_lin(0x84), 1.0)
skin_palm = (srgb_to_lin(0xcf), srgb_to_lin(0x96), srgb_to_lin(0x75), 1.0)
sleeve_c  = (srgb_to_lin(0x26), srgb_to_lin(0x3d), srgb_to_lin(0x4a), 1.0)

me = obj.data
col = me.color_attributes.new("Col", "FLOAT_COLOR", "CORNER")
reg_attr = me.attributes["region"]
reg_names = json.loads(obj["trino_regions"])
for poly in me.polygons:
    rname = reg_names[reg_attr.data[poly.index].value]
    c_val = skin_base
    if rname == "forearm" and poly.center.x < 0.08:
        c_val = sleeve_c
    elif rname in ("palm", "web") and poly.normal.z < -0.2:
        c_val = skin_palm
    for li in poly.loop_indices:
        col.data[li].color = c_val

# 6. Build Armature with VRM 1.0 joint names for leftLowerArm, leftHand, and 5 fingers
arm_data = bpy.data.armatures.new("LeftArmRig")
arm_obj = bpy.data.objects.new("LeftArmRig", arm_data)
bpy.context.scene.collection.objects.link(arm_obj)
bpy.context.view_layer.objects.active = arm_obj
bpy.ops.object.mode_set(mode="EDIT")

def add_bone(name, head, tail, parent=None):
    b = arm_data.edit_bones.new(name)
    b.head = Vector(head)
    b.tail = Vector(tail)
    if parent is not None:
        b.parent = arm_data.edit_bones[parent]
    return b

b_fore = add_bone("leftLowerArm", (0.0, 0.0, 0.0), (L_FORE, 0.0, 0.0))
b_hand = add_bone("leftHand", (L_FORE, 0.0, 0.0), (L_FORE + L_PALM, 0.0, 0.0), "leftLowerArm")

# Thumb chain
add_bone("leftThumbMetacarpal", j_th_cmc, j_th_mcp, "leftHand")
add_bone("leftThumbProximal",   j_th_mcp, j_th_ip,  "leftThumbMetacarpal")
add_bone("leftThumbDistal",     j_th_ip,  j_th_tip, "leftThumbProximal")

# 4 finger chains
vrm_finger = {
    "index":  ("leftIndexProximal",  "leftIndexIntermediate",  "leftIndexDistal"),
    "middle": ("leftMiddleProximal", "leftMiddleIntermediate", "leftMiddleDistal"),
    "ring":   ("leftRingProximal",   "leftRingIntermediate",   "leftRingDistal"),
    "little": ("leftLittleProximal", "leftLittleIntermediate", "leftLittleDistal"),
}
for fname, (b1n, b2n, b3n) in vrm_finger.items():
    js = finger_data[fname]["joints"]
    add_bone(b1n, js[0], js[1], "leftHand")
    add_bone(b2n, js[1], js[2], b1n)
    add_bone(b3n, js[2], js[3], b2n)

bpy.ops.object.mode_set(mode="OBJECT")

# Parent mesh to armature + Armature modifier
obj.parent = arm_obj
mod = obj.modifiers.new("Armature", "ARMATURE")
mod.object = arm_obj

# 7. Assign smooth weights by region + projection along each bone chain (<= 4 weights)
all_bones = [b.name for b in arm_data.bones]
vgs = {bn: obj.vertex_groups.new(name=bn) for bn in all_bones}

# Map each vertex to its primary region(s) from touching faces
v_regs = [set() for _ in range(len(me.vertices))]
for poly in me.polygons:
    rn = reg_names[reg_attr.data[poly.index].value]
    for vi in poly.vertices:
        v_regs[vi].add(rn)

def smoothstep(t):
    t = max(0.0, min(1.0, t))
    return t * t * (3.0 - 2.0 * t)

def blend_chain(p, joints, names, band=0.009):
    """Smooth weights along a 3-bone chain [j0, j1, j2, j3] with parent bone names[0]."""
    # names = [parent_name, b1, b2, b3], joints = [j0, j1, j2, j3]
    # Compute signed progress along each segment
    w = {}
    def proj(a, b):
        ab = b - a
        l2 = float(np.dot(ab, ab))
        return float(np.dot(p - a, ab) / max(l2, 1e-9)) * math.sqrt(l2)

    d0 = proj(joints[0], joints[1])
    l0 = float(np.linalg.norm(joints[1] - joints[0]))
    d1 = proj(joints[1], joints[2])
    l1 = float(np.linalg.norm(joints[2] - joints[1]))

    if d0 < band:
        t = smoothstep((d0 + band) / (2.0 * band))
        w[names[0]] = 1.0 - t
        w[names[1]] = t
    elif d0 < l0 - band:
        w[names[1]] = 1.0
    elif d1 < band:
        t = smoothstep((d1 + band) / (2.0 * band))
        w[names[1]] = 1.0 - t
        w[names[2]] = t
    elif d1 < l1 - band:
        w[names[2]] = 1.0
    else:
        d2 = proj(joints[2], joints[3])
        t = smoothstep((d2 + band) / (2.0 * band))
        w[names[2]] = 1.0 - t
        w[names[3]] = t
    return w

# Build explicit ring-based weight table before q.object() tidies vertex indices
# Since q.tidy() only drops unused verts and every vertex we added is used, indices match 1:1.
ring_weights = {}
for fname, (b1n, b2n, b3n) in vrm_finger.items():
    rs = finger_data[fname]["rings"]
    # rs[0] = kn1 (palm/web), rs[1]=MCP on, rs[2]=MCP after, rs[3]=mid prox,
    # rs[4..6]=PIP pre/on/post, rs[7..9]=DIP pre/on/post, rs[10]=tip
    schedule = [
        {"leftHand": 1.0},
        {"leftHand": 0.65, b1n: 0.35},
        {"leftHand": 0.25, b1n: 0.75},
        {b1n: 1.0},
        {b1n: 0.80, b2n: 0.20},
        {b1n: 0.50, b2n: 0.50},
        {b1n: 0.20, b2n: 0.80},
        {b2n: 0.80, b3n: 0.20},
        {b2n: 0.50, b3n: 0.50},
        {b2n: 0.20, b3n: 0.80},
        {b3n: 1.0},
    ]
    for r, w in zip(rs, schedule):
        for vi in r:
            ring_weights[vi] = w

thumb_schedule = [
    {"leftHand": 1.0},
    {"leftHand": 0.35, "leftThumbMetacarpal": 0.65},
    {"leftThumbMetacarpal": 0.80, "leftThumbProximal": 0.20},
    {"leftThumbMetacarpal": 0.50, "leftThumbProximal": 0.50},
    {"leftThumbMetacarpal": 0.20, "leftThumbProximal": 0.80},
    {"leftThumbProximal": 0.80, "leftThumbDistal": 0.20},
    {"leftThumbProximal": 0.50, "leftThumbDistal": 0.50},
    {"leftThumbProximal": 0.20, "leftThumbDistal": 0.80},
    {"leftThumbDistal": 1.0},
]
for r, w in zip(thumb_rings, thumb_schedule):
    for vi in r:
        ring_weights[vi] = w

for vi, v in enumerate(me.vertices):
    p = np.array([v.co.x, v.co.y, v.co.z])
    if vi in ring_weights:
        weights = ring_weights[vi]
    else:
        # Forearm / wrist / palm / cap verts
        wrist_band = 0.030
        if p[0] <= L_FORE - wrist_band:
            weights = {"leftLowerArm": 1.0}
        elif p[0] >= L_FORE + wrist_band:
            weights = {"leftHand": 1.0}
        else:
            t = smoothstep((p[0] - (L_FORE - wrist_band)) / (2.0 * wrist_band))
            weights = {"leftLowerArm": 1.0 - t, "leftHand": t}

    tot = sum(weights.values())
    for bn, wv in weights.items():
        if wv > 1e-4:
            vgs[bn].add([vi], wv / tot, "REPLACE")

bpy.context.view_layer.update()

# 8. Run Blender checks (quad_report + topo_check)
qrep = ns["quad_report"](obj)
tchk = ns["topo_check"](obj, profile="bends")

# 9. Export GLB
exp = ns["export_glb"]([arm_obj.name], OUT_GLB, animations=False, nla=False)

# 10. Render 4-side QA pictures (dorsal, palmar, thumb-side, pinky-side) + wireframe
scratch = os.path.join(REPO, "target", "trials", "run1_shots")
os.makedirs(scratch, exist_ok=True)
bbox = [arm_obj.matrix_world @ Vector(c) for c in obj.bound_box]
center = sum(bbox, Vector()) / 8.0
span = max(max(v[i] for v in bbox) - min(v[i] for v in bbox) for i in range(3))
ortho = span * 1.18

# Show vertex colors + Standard view transform
ns["vertex_color_mode"](True) if "vertex_color_mode" in ns else None
bpy.context.scene.view_settings.view_transform = "Standard"

views = [
    ("dorsal_top",   0,   88),
    ("palmar_bot",   0,  -88),
    ("thumb_front",  0,    8),
    ("pinky_back", 180,    8),
]
tiles = []
labels = []
for vname, az, el in views:
    p_sh = os.path.join(scratch, f"{vname}.png")
    tiles.append(ns["shot"](p_sh, az, el, center, ortho, res=400))
    labels.append(vname)

# Also wireframe pass on the same 4 views using a dark Wireframe modifier copy
wire_obj = obj.copy()
wire_obj.data = obj.data.copy()
bpy.context.scene.collection.objects.link(wire_obj)
wcol = wire_obj.data.color_attributes["Col"]
for i in range(len(wcol.data)):
    wcol.data[i].color = (0.04, 0.04, 0.06, 1.0)
wmod = wire_obj.modifiers.new("Wire", "WIREFRAME")
wmod.thickness = 0.0009
wmod.offset = 0.8
wmod.use_replace = True
for vname, az, el in views:
    p_w = os.path.join(scratch, f"{vname}_wire.png")
    tiles.append(ns["shot"](p_w, az, el, center, ortho, res=400))
    labels.append(vname + " wire")
bpy.data.objects.remove(wire_obj, do_unlink=True)

ns["sheet"](OUT_PNG, tiles, cols=4, labels=labels, title="Trial A Run 1 — Left Hand & Forearm")

elapsed = time.time() - t0
print("TRIAL_A_RUN1_SUMMARY:", json.dumps({
    "seconds": round(elapsed, 2),
    "quad_report": qrep,
    "topo_check": tchk,
    "glb": OUT_GLB,
    "png": OUT_PNG,
}, indent=2))
