# The lamplighter's model sheet, drawn by code (issues #387, #405).
#
#   blender --background --factory-startup --python tools/blender/lamplighter_sheet.py -- [out_dir]
#   (or: cargo xtask blender lamplighter --sheet)
#
# Our own design, no reference picture: a table of sections (SECTIONS below)
# is painted straight into four pictures, front, side, back and three-quarter,
# by the same orthographic camera at one scale, so the views agree by
# construction. Nothing here is a mesh and nothing is exported: the modeler
# works from `art/lamplighter/sheet.png` and the landmarks beside it.
#
# Space: meters, Z up, the character looks at -Y and its left hand is at +X
# (Blender's front view). It needs only numpy; Blender is here because it
# brings numpy to machines that have no Python of their own.
import json, math, os, sys
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
REPO_ROOT = os.path.abspath(os.path.join(HERE, "..", ".."))
PX = 512            # pixels per meter of the sheet
SS = 2              # drawn this many times larger, then averaged
VIEW_W, VIEW_H = 1.60, 2.00
GROUND = 0.10       # the ground's height above the picture's lower edge
VIEWS = [("front", 0.0), ("side", 90.0), ("back", 180.0), ("three_quarter", 40.0)]

SKIN, SKIN_D = (222, 168, 132), (190, 126, 98)
HAIR, HAIR_D = (158, 74, 44), (118, 50, 34)
COAT, COAT_D = (52, 82, 100), (36, 58, 76)
AMBER, AMBER_D = (222, 152, 62), (178, 112, 44)
SHIRT, TROUSERS = (232, 220, 192), (92, 74, 66)
BOOT, BOOT_D = (58, 46, 44), (40, 32, 32)
STRAP, BRASS = (138, 88, 52), (226, 186, 88)
WHITE, IRIS, INK = (246, 242, 234), (70, 112, 96), (38, 28, 34)

# Named heights and points: the contract between the sheet and the model.
LANDMARKS = {
    "skull_top": (0.0, 0.0, 1.760), "chin": (0.0, -0.085, 1.500),
    "eye_l": (0.043, -0.104, 1.615), "mouth": (0.0, -0.108, 1.545),
    "neck": (0.0, 0.010, 1.450), "shoulder_l": (0.180, 0.010, 1.400),
    "elbow_l": (0.378, 0.015, 1.202), "wrist_l": (0.555, 0.005, 1.025),
    "fingertip_l": (0.684, -0.004, 0.896), "chest": (0.0, 0.0, 1.270),
    "waist": (0.0, 0.0, 1.070), "hip_l": (0.092, 0.0, 0.930),
    "knee_l": (0.100, -0.005, 0.500), "ankle_l": (0.106, 0.018, 0.090),
    "toe_l": (0.120, -0.150, 0.030), "coat_hem": (0.0, 0.0, 0.470),
}


def catmull(rows, n):
    """Smooth rows of numbers: n samples through every row."""
    p = np.asarray(rows, float)
    if len(p) == 2:
        t = np.linspace(0, 1, n)[:, None]
        return p[0] * (1 - t) + p[1] * t
    q = np.vstack([2 * p[0] - p[1], p, 2 * p[-1] - p[-2]])
    s = np.linspace(0, len(p) - 1, n)
    i = np.minimum(s.astype(int), len(p) - 2)
    t = (s - i)[:, None]
    a, b, c, d = q[i], q[i + 1], q[i + 2], q[i + 3]
    return 0.5 * (2 * b + (c - a) * t + (2 * a - 5 * b + 4 * c - d) * t**2 + (3 * b - a - 3 * c + d) * t**3)


class Drawing:
    """Surfaces as clouds of painted points, denser than the pixels."""

    def __init__(self):
        self.parts = []

    def tube(self, rows, color, flat=True, arc=(0.0, 360.0), power=2.0, cap=False):
        """rows: (x, y, z, rx, ry). `flat`: the sections stay horizontal (body,
        head, coat); otherwise they are across the path (arms, fingers).
        arc: degrees drawn, 0 at -Y (the front) turning to +X. color: an RGB
        or a function (points, t, angle) -> RGB array."""
        r = np.asarray(rows, float)
        length = np.sum(np.linalg.norm(np.diff(r[:, :3], axis=0), axis=1)) + (r[:, 3:].max() if cap else 0)
        girth = 2 * math.pi * r[:, 3:].max() * (arc[1] - arc[0]) / 360.0
        dens = PX * SS * 1.7
        nu, nv = max(int(length * dens), 24), max(int(girth * dens), 24)
        s = catmull(r, 2048)  # then even steps along the path, or long spans leave gaps
        run = np.concatenate([[0], np.cumsum(np.linalg.norm(np.diff(s, axis=0), axis=1))])
        s = np.stack([np.interp(np.linspace(0, run[-1], nu), run, s[:, k]) for k in range(5)], 1)
        s[:, 3:] = np.maximum(s[:, 3:], 0.0005)
        if cap:  # close both ends with a dome
            for end in (0, -1):
                tip, radius = s[end], s[end, 3:].max()
                way = tip[:3] - s[end + 12 if end == 0 else end - 12][:3]
                way /= np.linalg.norm(way) + 1e-12
                f = np.linspace(0, math.pi / 2, max(int(radius * dens * 1.6), 12))[1:]
                dome = np.concatenate([tip[:3] + np.sin(f)[:, None] * way * radius * 0.6,
                                       tip[3:] * np.maximum(np.cos(f), 0.001)[:, None]], 1)
                s = np.concatenate([dome[::-1], s]) if end == 0 else np.concatenate([s, dome])
            nu = len(s)
        a = np.radians(np.linspace(arc[0], arc[1], nv))
        cs, sn = np.sin(a), -np.cos(a)
        e = 2.0 / power
        cs, sn = np.sign(cs) * np.abs(cs) ** e, np.sign(sn) * np.abs(sn) ** e
        if flat:
            u = np.tile([1.0, 0, 0], (nu, 1))
            v = np.tile([0.0, 1, 0], (nu, 1))
        else:
            d = np.gradient(s[:, :3], axis=0)
            d /= np.linalg.norm(d, axis=1)[:, None] + 1e-12
            v = np.tile([0.0, 1, 0], (nu, 1))
            v -= d * np.sum(v * d, 1)[:, None]
            v /= np.linalg.norm(v, axis=1)[:, None] + 1e-12
            u = np.cross(v, d)
        pts = (s[:, None, :3] + u[:, None] * (cs[None, :, None] * s[:, None, 3:4])
               + v[:, None] * (sn[None, :, None] * s[:, None, 4:5]))
        du, dv = np.gradient(pts, axis=0), np.gradient(pts, axis=1)
        nrm = np.cross(dv, du)
        nrm /= np.linalg.norm(nrm, axis=2)[..., None] + 1e-12
        out = np.sum(nrm * (pts - s[:, None, :3]), 2).mean()
        if out < 0:
            nrm = -nrm
        t = np.broadcast_to(np.linspace(0, 1, nu)[:, None], (nu, nv))
        ang = np.broadcast_to(np.linspace(arc[0], arc[1], nv)[None], (nu, nv))
        if callable(color):
            col = color(pts, t, ang)
        else:
            col = np.broadcast_to(np.asarray(color, float), pts.shape)
        self.parts.append((pts.reshape(-1, 3), nrm.reshape(-1, 3), np.asarray(col, float).reshape(-1, 3),
                           arc[1] - arc[0] < 359))

    def both(self, rows, color, **kw):
        self.tube(rows, color, **kw)
        r = [(-x, y, z, a, b) for x, y, z, a, b in rows]
        if "arc" in kw:
            kw["arc"] = (360 - kw["arc"][1], 360 - kw["arc"][0])
        self.tube(r, color, **kw)

    def render(self, azimuth):
        w, h = int(VIEW_W * PX * SS), int(VIEW_H * PX * SS)
        az = math.radians(azimuth)
        right = np.array([math.cos(az), math.sin(az), 0.0])
        away = np.array([-math.sin(az), math.cos(az), 0.0])  # from the camera into the picture
        light = 0.45 * right * -1 - 0.62 * away + np.array([0, 0, 0.64])
        light /= np.linalg.norm(light)
        depth = np.full(w * h, 1e9)
        color = np.zeros((w * h, 3))
        ident = np.zeros(w * h, int)
        for i, (p, n, c, opened) in enumerate(self.parts, 1):
            facing = -(n @ away)
            keep = np.ones(len(p), bool) if opened else facing > -0.05
            p, n, c, facing = p[keep], n[keep], c[keep], facing[keep]
            x = ((p @ right + VIEW_W / 2) * PX * SS).astype(int)
            y = ((VIEW_H - GROUND - p[:, 2]) * PX * SS).astype(int)
            ok = (x >= 0) & (x < w) & (y >= 0) & (y < h)
            idx, d = (y * w + x)[ok], (p @ away)[ok]
            n2 = np.where((facing[ok] < 0)[:, None], -n[ok], n[ok])
            lit = n2 @ light
            tone = np.where(lit > 0.18, 1.0, 0.74)[:, None]
            tone = np.where((facing[ok] < 0)[:, None], 0.62, tone)
            shade = c[ok] * tone
            order = np.argsort(-d, kind="stable")
            idx, d, shade = idx[order], d[order], shade[order]
            last = np.zeros(w * h, int) - 1
            last[idx] = np.arange(len(idx))
            hit = np.nonzero(last >= 0)[0]
            j = last[hit]
            nearer = d[j] < depth[hit]
            hit, j = hit[nearer], j[nearer]
            depth[hit], color[hit], ident[hit] = d[j], shade[j], i
        paper = np.array([244, 239, 228.0])
        img = np.where((ident == 0)[:, None], paper, color).reshape(h, w, 3)
        dep, idn = depth.reshape(h, w), ident.reshape(h, w)
        ink = np.zeros((h, w), bool)
        for ax in (0, 1):
            jump = np.abs(np.diff(np.minimum(dep, 50), axis=ax)) > 0.022
            edge = np.diff((idn == 0).astype(int), axis=ax) != 0
            sl = [slice(None)] * 2
            sl[ax] = slice(0, -1)
            ink[tuple(sl)] |= jump | edge
        for _ in range(SS):  # a pen two sheet pixels wide
            g = ink.copy()
            g[1:] |= ink[:-1]
            g[:, 1:] |= ink[:, :-1]
            ink = g
        img[ink] = INK
        return img.reshape(h // SS, SS, w // SS, SS, 3).mean((1, 3))


def head_color(p, t, a):
    """The face, drawn on the front of the head."""
    x, y, z = p[..., 0], p[..., 1], p[..., 2]
    c = np.broadcast_to(np.asarray(SKIN, float), p.shape).copy()
    front = y < -0.02
    ax = np.abs(x)

    def put(mask, rgb):
        c[mask & front] = rgb

    ex, ez = LANDMARKS["eye_l"][0], LANDMARKS["eye_l"][2]
    put(((ax - 0.062) / 0.020) ** 2 + ((z - 1.573) / 0.011) ** 2 < 1, (232, 150, 122))   # cheeks
    eye = ((ax - ex) / 0.023) ** 2 + ((z - ez) / 0.0155) ** 2 < 1
    put(eye, WHITE)
    ir = ((ax - ex) / 0.0115) ** 2 + ((z - ez) / 0.0135) ** 2 < 1
    put(eye & ir, IRIS)
    put(((ax - ex) / 0.0055) ** 2 + ((z - ez) / 0.0065) ** 2 < 1, INK)
    put(((ax - ex + 0.004) / 0.0032) ** 2 + ((z - ez - 0.005) / 0.0032) ** 2 < 1, WHITE)
    lid = np.abs(z - (ez + 0.0155 * np.sqrt(np.clip(1 - ((ax - ex) / 0.026) ** 2, 0, 1)))) < 0.0028
    put(lid & (np.abs(ax - ex) < 0.026), INK)
    brow = np.abs(z - (1.650 + 0.006 * np.cos((ax - 0.046) / 0.03 * 1.6))) < 0.0042
    put(brow & (np.abs(ax - 0.046) < 0.027), HAIR_D)
    mouth = np.abs(z - (1.5445 + 0.16 * ax * ax / 0.025)) < 0.0022
    put(mouth & (ax < 0.025), (128, 58, 52))
    put((np.abs(z - 1.5365) < 0.0014) & (ax < 0.011), SKIN_D)
    return c


def coat_color(p, t, a):
    c = np.broadcast_to(np.asarray(COAT, float), p.shape).copy()
    z = p[..., 2]
    # The lining's edge along the opening, a seam at the waist, the hem.
    d = np.minimum(a, 360 - a)
    c[d < 27.5] = AMBER
    c[np.abs(z - 1.062) < 0.005] = COAT_D
    c[z < 0.487] = COAT_D
    return c


def coat_at(z, lift=0.0):
    """Center y and radii of the coat's section at a height."""
    r = catmull(COAT_ROWS, 512)
    r = r[np.argsort(r[:, 2])]
    return [float(np.interp(z, r[:, 2], r[:, k])) + (lift if k > 2 else 0) for k in (1, 3, 4)]


def strap_points():
    """Over the right shoulder, down across the chest to the left hip and up the
    back, lying on the coat: (angle from the front towards +X, height)."""
    path = [(-62, 1.408), (-44, 1.375), (-26, 1.310), (-6, 1.235), (18, 1.150), (45, 1.065), (72, 1.000), (90, 0.985),
            (112, 1.010), (140, 1.090), (168, 1.195), (196, 1.290), (222, 1.365), (246, 1.408)]
    pts = []
    for a, z in path:
        y, rx, ry = coat_at(z, 0.006)
        pts.append((math.sin(math.radians(a)) * rx, y - math.cos(math.radians(a)) * ry, z))
    top = (-0.098, 0.012, 1.434)
    return [top] + pts + [top]


COAT_ROWS = [(0, 0.012, 1.440, 0.078, 0.070), (0, 0.012, 1.422, 0.120, 0.082), (0, 0.010, 1.396, 0.168, 0.098),
             (0, 0.004, 1.335, 0.182, 0.120), (0, 0.000, 1.250, 0.176, 0.124), (0, 0.000, 1.150, 0.160, 0.114),
             (0, 0.002, 1.065, 0.152, 0.110), (0, 0.006, 0.930, 0.190, 0.140), (0, 0.012, 0.740, 0.218, 0.168),
             (0, 0.018, 0.470, 0.246, 0.196)]


def lamplighter():
    d = Drawing()
    # Legs and boots.
    d.both([(0.092, 0.004, 0.930, 0.088, 0.096), (0.095, 0.000, 0.760, 0.078, 0.086), (0.100, -0.006, 0.500, 0.056, 0.061),
            (0.103, 0.012, 0.330, 0.055, 0.062)], TROUSERS)
    d.both([(0.103, 0.010, 0.375, 0.069, 0.074), (0.103, 0.014, 0.340, 0.066, 0.072), (0.104, 0.018, 0.220, 0.057, 0.064),
            (0.106, 0.018, 0.110, 0.050, 0.060), (0.107, 0.008, 0.055, 0.052, 0.075)],
           lambda p, t, a: np.where((t < 0.10)[..., None], BOOT_D, BOOT))
    d.both([(0.106, 0.075, 0.046, 0.036, 0.046), (0.108, 0.020, 0.052, 0.047, 0.052), (0.113, -0.055, 0.045, 0.051, 0.045),
            (0.118, -0.115, 0.036, 0.049, 0.036), (0.120, -0.152, 0.028, 0.034, 0.027)],
           lambda p, t, a: np.where((p[..., 2] < 0.016)[..., None], BOOT_D, BOOT), flat=False, cap=True)
    # Shirt and hips, seen through the open coat.
    d.tube([(0, 0.004, 0.850, 0.135, 0.092), (0, 0.004, 0.930, 0.158, 0.108), (0, 0, 1.010, 0.140, 0.098)], TROUSERS)
    d.tube([(0, 0, 1.000, 0.138, 0.097), (0, 0, 1.070, 0.128, 0.092), (0, -0.002, 1.180, 0.143, 0.102),
            (0, 0.000, 1.290, 0.156, 0.108), (0, 0.006, 1.390, 0.128, 0.086), (0, 0.010, 1.440, 0.062, 0.062)],
           lambda p, t, a: np.where(((np.abs(p[..., 0]) < 0.0035) & (p[..., 1] < 0))[..., None], (196, 180, 150), SHIRT))
    d.tube([(0, 0, 1.012, 0.143, 0.102), (0, 0, 1.046, 0.137, 0.099)],
           lambda p, t, a: np.where(((np.abs(p[..., 0]) < 0.020) & (p[..., 1] < 0))[..., None], BRASS, STRAP))
    # The coat: open at the front, knee-length.
    d.tube(COAT_ROWS,
           coat_color, arc=(24, 336))
    # Collar and neckerchief.
    d.tube([(0, 0.012, 1.420, 0.100, 0.088), (0, 0.016, 1.448, 0.084, 0.078), (0, 0.022, 1.480, 0.080, 0.076)],
           lambda p, t, a: np.where((t > 0.88)[..., None], AMBER, COAT), arc=(48, 312))
    d.tube([(0, 0.004, 1.425, 0.074, 0.070), (0, 0.004, 1.448, 0.066, 0.064), (0, 0.006, 1.468, 0.056, 0.056)], AMBER)
    d.tube([(0, -0.066, 1.440, 0.016, 0.012), (0.004, -0.086, 1.400, 0.026, 0.010), (0.006, -0.104, 1.345, 0.004, 0.006)],
           AMBER)
    # Sleeves to the elbow with a turned cuff, bare forearms.
    d.both([(0.120, 0.010, 1.392, 0.030, 0.050), (0.158, 0.010, 1.375, 0.056, 0.068), (0.200, 0.010, 1.352, 0.062, 0.070),
            (0.262, 0.012, 1.310, 0.058, 0.063),
            (0.340, 0.014, 1.240, 0.054, 0.058)], COAT, flat=False)
    d.both([(0.325, 0.014, 1.255, 0.060, 0.064), (0.362, 0.015, 1.218, 0.059, 0.063)],
           lambda p, t, a: np.where(((t < 0.12) | (t > 0.88))[..., None], AMBER_D, AMBER), flat=False)
    d.both([(0.350, 0.014, 1.230, 0.040, 0.042), (0.378, 0.015, 1.202, 0.039, 0.041), (0.420, 0.012, 1.160, 0.041, 0.040),
            (0.490, 0.008, 1.090, 0.033, 0.030), (0.555, 0.005, 1.025, 0.026, 0.021), (0.572, 0.004, 1.008, 0.028, 0.021)],
           SKIN, flat=False)
    # The hand, palm turned to the thigh: fingers along the arm.
    d.both([(0.556, 0.004, 1.024, 0.027, 0.021), (0.580, 0.002, 1.000, 0.023, 0.037), (0.610, 0.000, 0.970, 0.019, 0.043),
            (0.632, 0.000, 0.948, 0.015, 0.040)], SKIN, flat=False, cap=True)
    for off, ln, r in ((-0.031, 0.072, 0.0092), (-0.010, 0.083, 0.0096), (0.011, 0.077, 0.0092), (0.031, 0.060, 0.0082)):
        x0, z0, k = 0.622, 0.958, ln / 0.083 * 0.0625
        d.both([(x0, off, z0, r, r), (x0 + k * 0.5, off * 1.03, z0 - k * 0.5 - 0.001, r, r * 0.98),
                (x0 + k * 0.92, off, z0 - k * 1.05, r * 0.8, r * 0.8)], SKIN, flat=False, cap=True)
    d.both([(0.580, -0.026, 1.000, 0.013, 0.014), (0.594, -0.052, 0.978, 0.0115, 0.012), (0.603, -0.066, 0.948, 0.0085, 0.009)],
           SKIN, flat=False, cap=True)
    # Neck and head.
    d.tube([(0, 0.012, 1.420, 0.052, 0.052), (0, 0.012, 1.530, 0.047, 0.050)], SKIN)
    d.tube([(0, -0.050, 1.499, 0.012, 0.018), (0, -0.040, 1.507, 0.042, 0.050), (0, -0.022, 1.530, 0.066, 0.078),
            (0, -0.010, 1.565, 0.084, 0.096), (0, -0.004, 1.615, 0.094, 0.104), (0, 0.004, 1.670, 0.096, 0.108),
            (0, 0.008, 1.715, 0.080, 0.092), (0, 0.010, 1.745, 0.048, 0.058), (0, 0.010, 1.760, 0.006, 0.008)],
           head_color)
    d.tube([(0, -0.104, 1.618, 0.006, 0.006), (0, -0.114, 1.596, 0.009, 0.010), (0, -0.121, 1.580, 0.0125, 0.013),
            (0, -0.110, 1.571, 0.008, 0.006)], SKIN, cap=True)
    d.both([(0.092, 0.004, 1.566, 0.009, 0.010), (0.102, 0.008, 1.596, 0.011, 0.020), (0.106, 0.014, 1.634, 0.009, 0.018)],
           lambda p, t, a: np.where((np.abs(t - 0.5) < 0.12)[..., None], SKIN_D, SKIN), cap=True)
    # Short hair: a cap to the ears and nape, a fringe in solid locks, and two loose ones.
    d.tube([(0, 0.050, 1.545, 0.070, 0.055), (0, 0.038, 1.590, 0.096, 0.082), (0, 0.024, 1.650, 0.108, 0.104),
            (0, 0.014, 1.705, 0.100, 0.108), (0, 0.010, 1.752, 0.066, 0.076), (0, 0.010, 1.782, 0.010, 0.012)],
           HAIR, arc=(100, 260))
    for k in range(9):  # the side hair, in locks that shorten towards the temple
        a, z = math.radians(98 + k * 3.4), 1.612 - 0.0065 * k - 0.012 * (k % 2)
        d.both([(math.sin(a) * 0.076, 0.018 - math.cos(a) * 0.076, 1.735, 0.010, 0.012),
                (math.sin(a) * 0.107, 0.020 - math.cos(a) * 0.106, 1.690, 0.015, 0.016),
                (math.sin(a) * 0.106, 0.022 - math.cos(a) * 0.104, z + 0.02, 0.011, 0.013),
                (math.sin(a) * 0.101, 0.018 - math.cos(a) * 0.100, z, 0.002, 0.003)], HAIR)
    d.tube([(0, 0.010, 1.668, 0.106, 0.124), (0, 0.010, 1.712, 0.098, 0.116), (0, 0.010, 1.754, 0.066, 0.080),
            (0, 0.010, 1.783, 0.010, 0.012)], HAIR)
    for x, tipx, z in ((-0.074, -0.092, 1.622), (-0.044, -0.064, 1.640), (-0.012, -0.030, 1.650), (0.022, 0.006, 1.652),
                       (0.054, 0.052, 1.644), (0.080, 0.092, 1.628)):
        y = -0.118 * math.sqrt(max(0.0, 1 - (x / 0.115) ** 2))
        d.tube([(x * 0.8, y * 0.80, 1.722, 0.018, 0.012), (x, y, 1.684, 0.021, 0.012), (tipx, y * 0.985, z, 0.003, 0.003)],
               HAIR, flat=False)
    d.tube([(0.010, -0.080, 1.762, 0.016, 0.014), (0.032, -0.132, 1.742, 0.015, 0.012), (0.062, -0.152, 1.690, 0.011, 0.009),
            (0.072, -0.142, 1.640, 0.002, 0.002)], HAIR_D, flat=False)
    d.tube([(-0.070, 0.090, 1.705, 0.017, 0.015), (-0.106, 0.112, 1.660, 0.014, 0.012), (-0.112, 0.128, 1.600, 0.010, 0.009),
            (-0.096, 0.134, 1.550, 0.002, 0.002)], HAIR_D, flat=False)
    # Strap with its lamp pouch on the left hip.
    d.tube([(x, y, z, 0.021, 0.005) for x, y, z in strap_points()], STRAP, flat=False)
    d.tube([(0.222, 0.020, 0.880, 0.026, 0.052), (0.226, 0.020, 0.930, 0.030, 0.056), (0.216, 0.022, 0.990, 0.024, 0.050)],
           lambda p, t, a: np.where((np.abs(t - 0.62) < 0.05)[..., None], BRASS, STRAP), cap=True, power=3.0)
    for z in (1.310, 1.220, 1.130):  # buttons on the coat's left edge
        d.tube([(0.098, -0.110, z - 0.009, 0.004, 0.008), (0.098, -0.112, z, 0.010, 0.010), (0.098, -0.110, z + 0.009, 0.004, 0.008)],
               BRASS, cap=True)
    return d


def write_png(path, a):
    import struct, zlib
    a = np.clip(np.rint(a), 0, 255).astype(np.uint8)
    h, w, _ = a.shape
    raw = np.concatenate([np.zeros((h, 1), np.uint8), a.reshape(h, -1)], 1).tobytes()

    def chunk(k, b):
        return struct.pack(">I", len(b)) + k + b + struct.pack(">I", zlib.crc32(k + b))

    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


# What each flat color belongs to, so `ref_tools.compare` can leave hair and
# clothes out of a comparison with the body.
PART_COLORS = {
    "hair": (HAIR, HAIR_D),
    "coat": (COAT, COAT_D, AMBER, AMBER_D, SHIRT, STRAP, BRASS),
    "legs": (TROUSERS, BOOT, BOOT_D),
    "skin": (SKIN, SKIN_D, (232, 150, 122), WHITE, IRIS),
}


def tones(colors):
    """The three tones `render` gives a color: lit, in shadow, turned away."""
    return sorted({"#%02x%02x%02x" % tuple(int(round(v * k)) for v in c) for c in colors for k in (1.0, 0.74, 0.62)})


def main():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    out = os.path.abspath(argv[0]) if argv else os.path.join(REPO_ROOT, "art", "lamplighter")
    os.makedirs(out, exist_ok=True)
    drawing = lamplighter()
    pics = [drawing.render(az) for _, az in VIEWS]
    write_png(os.path.join(out, "sheet.png"), np.concatenate(pics, 1))
    w, h = int(VIEW_W * PX), int(VIEW_H * PX)
    sheet = {
        "image": "sheet.png", "height_m": 1.76, "px_per_m": PX,
        "views": [{"name": n, "azimuth_deg": az, "rect_px": [i * w, 0, w, h],
                   "axis_px": i * w + w / 2, "ground_px": h - GROUND * PX} for i, (n, az) in enumerate(VIEWS)],
        "part_colors": {k: tones(v) for k, v in PART_COLORS.items()}, "part_ink": tones([INK])[-1:], "part_grow": 12,
        "landmarks": {k: {"point_m": list(v), "loose": k in ("eye_l", "mouth", "coat_hem")} for k, v in LANDMARKS.items()},
    }
    with open(os.path.join(out, "sheet.json"), "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps(sheet, indent=2) + "\n")
    print("LAMPLIGHTER_SHEET " + json.dumps({"ok": True, "out": out}))


if __name__ == "__main__":
    main()
