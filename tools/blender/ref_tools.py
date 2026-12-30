# Reference sheets, orthographic elevations, landmarks, and silhouette
# comparison against Blender meshes (issues #390, #371).
#
# Load: exec(open(r"<repo>/tools/blender/ref_tools.py", encoding="utf-8").read(), ns)
#
#   v = ns["elevation"](img, height_m=3.2, yaw=0.0)           # one plane + camera at true scale
#   s = ns["sheet"]("art/lamplighter/sheet.json")             # multi-view sheet built on elevation
#   c = ns["sheet_check"](s)                                  # cross-view scale, height, ground, symmetry
#   lm = ns["landmarks"](s)                                   # read/write named points; triangulate 2D marks
#   r = ns["raster"](objs, s["views"]["front"]["camera"])     # exact numpy mask, depth, object_id, attributes
#   m = ns["silhouette"](objs, s["views"]["front"]["camera"]) # boolean mask from raster
#   d = ns["compare"](objs, s, part=None)                     # IoU, outline distances, landmark deltas + sentences
#   p = ns["overlay"](objs, s, "front", "out/front.png")      # drawing + model outlines, camera stats, 10 cm bar
#   g = ns["write_gate"](d, "out/gate.json")                  # {ok, summary, fingerprint?, numbers, pictures}
#
# CLI check mode (used by `cargo xtask blender lamplighter --sheet`):
#   blender -b --factory-startup --python-exit-code 1 -P tools/blender/ref_tools.py -- --check <sheet.json>
#
# Space: meters, Z up, facing -Y, character left at +X (matches lamplighter_sheet.py,
# body_tools.py, qa_render.py). yaw/azimuth 0 deg looks from -Y toward +Y; 90 deg
# looks from +X toward -X; 180 deg looks from +Y toward -Y.
# Pure stdlib + bpy/mathutils + numpy.
import bpy, json, math, os, struct, sys, zlib
import numpy as np
import mathutils, mathutils.kdtree

# ---- tiny built-in 5x7 bitmap font (private to ref_tools) ------------------
_REF_FONT = {
    " ": (0, 0, 0, 0, 0, 0, 0),
    "0": (0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E),
    "1": (0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E),
    "2": (0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F),
    "3": (0x1F, 0x02, 0x04, 0x02, 0x01, 0x11, 0x0E),
    "4": (0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02),
    "5": (0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E),
    "6": (0x06, 0x08, 0x10, 0x1E, 0x11, 0x11, 0x0E),
    "7": (0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08),
    "8": (0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E),
    "9": (0x0E, 0x11, 0x11, 0x0F, 0x01, 0x02, 0x0C),
    "A": (0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11),
    "B": (0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E),
    "C": (0x0E, 0x11, 0x10, 0x10, 0x10, 0x11, 0x0E),
    "D": (0x1C, 0x12, 0x11, 0x11, 0x11, 0x12, 0x1C),
    "E": (0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x1F),
    "F": (0x1F, 0x10, 0x10, 0x1E, 0x10, 0x10, 0x10),
    "G": (0x0E, 0x11, 0x10, 0x17, 0x11, 0x11, 0x0F),
    "H": (0x11, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11),
    "I": (0x0E, 0x04, 0x04, 0x04, 0x04, 0x04, 0x0E),
    "J": (0x07, 0x02, 0x02, 0x02, 0x02, 0x12, 0x0C),
    "K": (0x11, 0x12, 0x14, 0x18, 0x14, 0x12, 0x11),
    "L": (0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F),
    "M": (0x11, 0x1B, 0x15, 0x15, 0x11, 0x11, 0x11),
    "N": (0x11, 0x19, 0x15, 0x13, 0x11, 0x11, 0x11),
    "O": (0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E),
    "P": (0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10),
    "Q": (0x0E, 0x11, 0x11, 0x11, 0x15, 0x12, 0x0D),
    "R": (0x1E, 0x11, 0x11, 0x1E, 0x14, 0x12, 0x11),
    "S": (0x0F, 0x10, 0x10, 0x0E, 0x01, 0x01, 0x1E),
    "T": (0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04),
    "U": (0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E),
    "V": (0x11, 0x11, 0x11, 0x11, 0x11, 0x0A, 0x04),
    "W": (0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11),
    "X": (0x11, 0x11, 0x0A, 0x04, 0x0A, 0x11, 0x11),
    "Y": (0x11, 0x11, 0x0A, 0x04, 0x04, 0x04, 0x04),
    "Z": (0x1F, 0x01, 0x02, 0x04, 0x08, 0x10, 0x1F),
    ".": (0x00, 0x00, 0x00, 0x00, 0x00, 0x0C, 0x0C),
    ",": (0x00, 0x00, 0x00, 0x00, 0x04, 0x04, 0x08),
    ":": (0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00),
    "-": (0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00),
    "+": (0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00),
    "=": (0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00),
    "/": (0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10),
    "(": (0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02),
    ")": (0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08),
    "%": (0x18, 0x19, 0x02, 0x04, 0x08, 0x13, 0x03),
    "_": (0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F),
    ">": (0x10, 0x08, 0x04, 0x02, 0x04, 0x08, 0x10),
    "<": (0x02, 0x04, 0x08, 0x10, 0x08, 0x04, 0x02),
}


def _ref_text(img, x, y, text, color=(255, 255, 255), scale=1, bg=None, pad=2):
    """Draw uppercase ASCII text onto an (H, W, 3) uint8 image in-place."""
    s = str(text).upper()
    h, w = img.shape[:2]
    gw, gh = 6 * scale, 7 * scale
    tw = max(0, len(s) * gw - scale)
    if bg is not None and tw > 0:
        x0, y0 = max(0, x - pad), max(0, y - pad)
        x1, y1 = min(w, x + tw + pad), min(h, y + gh + pad)
        if x1 > x0 and y1 > y0:
            if len(bg) == 4:
                a = bg[3] / 255.0
                img[y0:y1, x0:x1] = np.clip(
                    img[y0:y1, x0:x1] * (1.0 - a) + np.asarray(bg[:3], float) * a, 0, 255
                ).astype(np.uint8)
            else:
                img[y0:y1, x0:x1] = bg[:3]
    col = np.asarray(color, np.uint8)
    cx = x
    for ch in s:
        rows = _REF_FONT.get(ch, _REF_FONT[" "])
        for r, bits in enumerate(rows):
            if not bits:
                continue
            py0 = y + r * scale
            py1 = py0 + scale
            if py1 <= 0 or py0 >= h:
                continue
            for c in range(5):
                if bits & (1 << (4 - c)):
                    px0 = cx + c * scale
                    px1 = px0 + scale
                    if px1 <= 0 or px0 >= w:
                        continue
                    img[max(0, py0):min(h, py1), max(0, px0):min(w, px1)] = col
        cx += gw


# ---- image I/O -------------------------------------------------------------
def _write_png(path, arr):
    """Write an (H, W, 3) or (H, W, 4) uint8/float array as PNG (top-to-bottom)."""
    a = np.asarray(arr)
    if a.dtype.kind == "f":
        a = np.clip(np.rint(a * (255.0 if a.max() <= 1.0 + 1e-6 else 1.0)), 0, 255).astype(np.uint8)
    else:
        a = np.clip(a, 0, 255).astype(np.uint8)
    if a.ndim == 2:
        a = np.repeat(a[:, :, None], 3, axis=2)
    h, w, ch = a.shape
    ctype = 6 if ch == 4 else 2
    if ch not in (3, 4):
        raise ValueError(f"unsupported channel count: {ch}")
    raw = np.concatenate([np.zeros((h, 1), np.uint8), a.reshape(h, -1)], axis=1).tobytes()

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "wb") as f:
        f.write(
            b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, ctype, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 6))
            + chunk(b"IEND", b"")
        )
    return path


def _load_image(src):
    """Load an image file or numpy array into (H, W, 4) uint8 (top-to-bottom) and has_alpha bool."""
    if isinstance(src, np.ndarray):
        a = src
        if a.dtype.kind == "f":
            scale = 255.0 if (a.size == 0 or float(a.max()) <= 1.0 + 1e-6) else 1.0
            a = np.clip(np.rint(a * scale), 0, 255).astype(np.uint8)
        else:
            a = np.clip(a, 0, 255).astype(np.uint8)
        if a.ndim == 2:
            a = np.repeat(a[:, :, None], 3, axis=2)
        if a.shape[2] == 3:
            alpha = np.full(a.shape[:2] + (1,), 255, np.uint8)
            return np.concatenate([a, alpha], axis=2), False
        return a[:, :, :4].copy(), True
    path = os.path.abspath(os.fspath(src))
    img = bpy.data.images.load(path, check_existing=False)
    try:
        w, h = int(img.size[0]), int(img.size[1])
        buf = np.empty(w * h * 4, dtype=np.float32)
        img.pixels.foreach_get(buf)
        rgba = np.clip(np.rint(buf.reshape(h, w, 4)[::-1] * 255.0), 0, 255).astype(np.uint8)
        has_alpha = bool(img.channels == 4 and rgba[:, :, 3].min() < 255)
        return rgba, has_alpha
    finally:
        bpy.data.images.remove(img)


def _norm_rgb(col):
    """Normalize an RGB(A) color, or "#rrggbb", to (3,) float in 0..255."""
    if isinstance(col, str):
        return np.array([int(col.lstrip("#")[i:i + 2], 16) for i in (0, 2, 4)], dtype=np.float64)
    c = np.asarray(col, dtype=np.float64).ravel()[:3]
    if c.max() <= 1.0 + 1e-6 and any(0.0 < v < 1.0 for v in c):
        c = c * 255.0
    elif c.max() <= 1.0 + 1e-6 and np.asarray(col).dtype.kind == "f":
        c = c * 255.0
    return c


def _norm_tol(tol):
    """Normalize tolerance to 0..255 scale (values <= 1.0 are treated as 0..1)."""
    t = float(tol)
    return t * 255.0 if t <= 1.0 else t


def _color_distance(planes, col):
    """Largest difference of a channel, 0..255: `planes` is (3, ..) (much faster than max over a last axis of 3)."""
    d = np.abs(planes[0] - np.float32(col[0]))
    for p, c in zip(planes[1:], col[1:]):
        np.maximum(d, np.abs(p - np.float32(c)), out=d)
    return d


def _foreground_mask(rgba, has_alpha, bg=None, bg_tol=0.02):
    """Extract boolean foreground mask and detected background RGB (0..255)."""
    rgb = rgba[:, :, :3]
    alpha = rgba[:, :, 3]
    tol255 = _norm_tol(bg_tol)

    if bg == "alpha" or (bg is None and has_alpha and float(alpha.min()) < 128.0):
        # Alpha-keyed background: default threshold 127.5 unless a tighter alpha tolerance was explicit.
        thr = tol255 if bg == "alpha" else max(tol255, 127.5)
        return alpha > thr, None

    if bg is None:
        corners = np.array([rgb[0, 0], rgb[0, -1], rgb[-1, 0], rgb[-1, -1]], dtype=np.float64)
        bg_rgb = np.median(corners, axis=0)
    else:
        bg_rgb = _norm_rgb(bg)

    fg = _color_distance(np.ascontiguousarray(rgb.transpose(2, 0, 1), dtype=np.float32), bg_rgb) > tol255
    return fg, [int(round(v)) for v in bg_rgb]


def _part_masks(rgba, fg, rect, full_shape, masks=None, part_colors=None, part_tol=0.06, part_grow=0, part_ink=None, base_dir=None):
    """Build per-part boolean masks from explicit mask files/arrays and/or flat colors.
    A pixel goes to the part of its nearest color; `part_ink` names the colors of lines,
    which are no part. With `part_grow` > 0 what is under 3 pixels wide (soft edges that look
    like another color) is dropped, then the parts grow that many steps into what has none
    (so name the color of every part, or the ones you name grow into the others)."""
    h, w = fg.shape
    out = {}
    if masks:
        rx, ry, rw, rh = rect
        for pname, spec in masks.items():
            if isinstance(spec, np.ndarray):
                arr = spec
                if arr.dtype == bool:
                    m = arr
                else:
                    if arr.ndim == 3:
                        m = arr[:, :, 3] > 127 if arr.shape[2] == 4 and arr[:, :, 3].min() < 255 else arr[:, :, :3].max(axis=2) > 127
                    else:
                        m = arr > (0.5 if arr.dtype.kind == "f" else 127)
                if m.shape == full_shape[:2] and m.shape != (h, w):
                    m = m[ry:ry + rh, rx:rx + rw]
                out[pname] = np.asarray(m, dtype=bool)
            else:
                p = os.fspath(spec)
                if base_dir and not os.path.isabs(p):
                    p = os.path.join(base_dir, p)
                mrgba, malpha = _load_image(p)
                if mrgba.shape[:2] == full_shape[:2] and mrgba.shape[:2] != (h, w):
                    mrgba = mrgba[ry:ry + rh, rx:rx + rw]
                if malpha and mrgba[:, :, 3].min() < 128:
                    out[pname] = mrgba[:, :, 3] > 127
                else:
                    out[pname] = mrgba[:, :, :3].max(axis=2) > 127
    if part_colors:
        names, cols, owner = list(part_colors), [], []
        for i, spec in enumerate([part_ink or []] + [part_colors[n] for n in names]):
            single = isinstance(spec, str) or (len(spec) and not isinstance(spec[0], (str, list, tuple, np.ndarray)))
            for col in [spec] if single else spec:
                cols.append(_norm_rgb(col))
                owner.append(i)
        rgb = np.ascontiguousarray(rgba[:, :, :3][fg].T, dtype=np.float32)
        best = np.full(rgb.shape[1], np.inf, dtype=np.float32)
        lab = np.zeros(rgb.shape[1], dtype=np.int32)
        for c, i in zip(cols, owner):
            d = _color_distance(rgb, c)
            near = d < best
            best[near], lab[near] = d[near], i
        lab[best > _norm_tol(part_tol)] = 0
        label = np.zeros((h, w), dtype=np.int32)
        label[fg] = lab
        if part_grow:
            core = np.zeros_like(label)  # the middles of 3 x 3 squares of one part
            c = label[1:-1, 1:-1]
            same = c > 0
            for dy in (-1, 0, 1):
                for dx in (-1, 0, 1):
                    same &= label[1 + dy:h - 1 + dy, 1 + dx:w - 1 + dx] == c
            core[1:-1, 1:-1][same] = c[same]
            full = np.zeros_like(label)
            for dy in (-1, 0, 1):  # and the squares themselves
                for dx in (-1, 0, 1):
                    m = core[1:-1, 1:-1]
                    full[1 + dy:h - 1 + dy, 1 + dx:w - 1 + dx][m > 0] = m[m > 0]
            label = full
        for _ in range(int(part_grow)):
            old = label.copy()
            for dst, src in ((np.s_[1:], np.s_[:-1]), (np.s_[:-1], np.s_[1:]),
                             (np.s_[:, 1:], np.s_[:, :-1]), (np.s_[:, :-1], np.s_[:, 1:])):
                take = (label[dst] == 0) & (old[src] > 0) & fg[dst]
                label[dst][take] = old[src][take]
        for i, pname in enumerate(names, 1):
            m = label == i
            out[pname] = (out[pname] | m) if pname in out else m
    return out


# ---- camera math & Blender objects -----------------------------------------
def _axes(yaw_deg):
    """Return (right, away) unit 3D vectors for an orthographic camera at yaw_deg.
    yaw=0: from -Y looking to +Y (right=+X, away=+Y).
    yaw=90: from +X looking to -X (right=+Y, away=-X)."""
    a = math.radians(float(yaw_deg))
    right = np.array([math.cos(a), math.sin(a), 0.0], dtype=np.float64)
    away = np.array([-math.sin(a), math.cos(a), 0.0], dtype=np.float64)
    return right, away


def _make_camera_dict(name, yaw_deg, w, h, px_per_m, axis_local, ground_local, rect_px, cam_dist=10.0):
    right, away = _axes(yaw_deg)
    s_center = (w * 0.5 - axis_local) / px_per_m
    z_center = (ground_local - h * 0.5) / px_per_m
    center = right * s_center + np.array([0.0, 0.0, z_center], dtype=np.float64)
    return {
        "name": str(name),
        "yaw_deg": float(yaw_deg),
        "azimuth_deg": float(yaw_deg),
        "ortho_scale": float(max(w, h) / px_per_m),
        "center": [float(center[0]), float(center[1]), float(center[2])],
        "resolution": [int(w), int(h)],
        "px_per_m": float(px_per_m),
        "axis_px": float(axis_local),
        "ground_px": float(ground_local),
        "rect_px": [int(x) for x in rect_px],
        "right": [float(right[0]), float(right[1]), 0.0],
        "away": [float(away[0]), float(away[1]), 0.0],
        "cam_dist": float(cam_dist),
    }


def project_point(point_m, camera):
    """Project a 3D world point (x, y, z) to view-local (u_px, v_px, depth_m)."""
    p = np.asarray(point_m, dtype=np.float64)
    right = np.asarray(camera["right"], dtype=np.float64)
    away = np.asarray(camera["away"], dtype=np.float64)
    ppm = float(camera["px_per_m"])
    u = float(np.dot(p, right) * ppm + camera["axis_px"])
    v = float(camera["ground_px"] - p[2] * ppm)
    d = float(np.dot(p, away))
    return (u, v, d)


def _ensure_collection(name="RefSheets"):
    col = bpy.data.collections.get(name)
    if col is None:
        col = bpy.data.collections.new(name)
        bpy.context.scene.collection.children.link(col)
    return col


def _create_camera_obj(camera, collection=None):
    """Create or replace a Blender orthographic camera matching `camera`."""
    cname = f"RefCam_{camera['name']}"
    old = bpy.data.objects.get(cname)
    if old is not None:
        old_cam = old.data
        bpy.data.objects.remove(old, do_unlink=True)
        bpy.data.cameras.remove(old_cam)
    cam_data = bpy.data.cameras.new(cname)
    cam_data.type = 'ORTHO'
    cam_data.sensor_fit = 'AUTO'
    cam_data.ortho_scale = float(camera["ortho_scale"])
    cam_data.clip_start = 0.01
    cam_data.clip_end = max(100.0, float(camera.get("cam_dist", 10.0)) * 4.0)
    cam_obj = bpy.data.objects.new(cname, cam_data)
    (collection or _ensure_collection()).objects.link(cam_obj)
    center = mathutils.Vector(camera["center"])
    away = mathutils.Vector(camera["away"])
    dist = float(camera.get("cam_dist", 10.0))
    cam_obj.location = center - away * dist
    cam_obj.rotation_euler = away.to_track_quat('-Z', 'Y').to_euler()
    cam_obj["trino_ref_camera"] = json.dumps(camera)
    return cam_obj


def _create_plane_obj(camera, image_path, full_w, full_h, plane_offset=2.0, collection=None):
    """Create or replace a textured reference plane at true scale with feet at z=0 and center line on axis."""
    pname = f"RefPlane_{camera['name']}"
    old = bpy.data.objects.get(pname)
    if old is not None:
        old_me = old.data
        bpy.data.objects.remove(old, do_unlink=True)
        bpy.data.meshes.remove(old_me)
    w, h = camera["resolution"]
    ppm = float(camera["px_per_m"])
    ax, gr = float(camera["axis_px"]), float(camera["ground_px"])
    right = np.asarray(camera["right"], dtype=np.float64)
    away = np.asarray(camera["away"], dtype=np.float64)
    d = away * float(plane_offset)

    s_l = (0.0 - ax) / ppm
    s_r = (w - ax) / ppm
    z_b = (gr - h) / ppm
    z_t = (gr - 0.0) / ppm
    verts = [
        tuple((right * s_l + np.array([0.0, 0.0, z_b]) + d).tolist()),
        tuple((right * s_r + np.array([0.0, 0.0, z_b]) + d).tolist()),
        tuple((right * s_r + np.array([0.0, 0.0, z_t]) + d).tolist()),
        tuple((right * s_l + np.array([0.0, 0.0, z_t]) + d).tolist()),
    ]
    me = bpy.data.meshes.new(pname)
    me.from_pydata(verts, [], [(0, 1, 2, 3)])
    uv_layer = me.uv_layers.new(name="UVMap")
    rx, ry, rw, rh = camera["rect_px"]
    u0, u1 = rx / float(full_w), (rx + rw) / float(full_w)
    v1, v0 = 1.0 - ry / float(full_h), 1.0 - (ry + rh) / float(full_h)
    for loop, uv in zip(me.loops, ((u0, v0), (u1, v0), (u1, v1), (u0, v1))):
        uv_layer.data[loop.index].uv = uv

    obj = bpy.data.objects.new(pname, me)
    (collection or _ensure_collection()).objects.link(obj)
    if image_path and os.path.exists(image_path):
        mname = f"RefMat_{camera['name']}"
        mat = bpy.data.materials.get(mname) or bpy.data.materials.new(mname)
        mat.use_nodes = True
        nt = mat.node_tree
        nt.nodes.clear()
        out_n = nt.nodes.new("ShaderNodeOutputMaterial")
        em_n = nt.nodes.new("ShaderNodeEmission")
        tex_n = nt.nodes.new("ShaderNodeTexImage")
        tex_n.image = bpy.data.images.load(os.path.abspath(image_path), check_existing=True)
        nt.links.new(tex_n.outputs["Color"], em_n.inputs["Color"])
        nt.links.new(em_n.outputs["Emission"], out_n.inputs["Surface"])
        obj.data.materials.append(mat)
    obj["trino_ref_view"] = camera["name"]
    return obj


def _create_figure_obj(camera, figure_m, plane_offset, collection=None):
    """A flat person `figure_m` tall on the drawing's plane, beside it: the eye's own scale."""
    name = f"RefFigure_{camera['name']}"
    old = bpy.data.objects.get(name)
    if old is not None:
        old_me = old.data
        bpy.data.objects.remove(old, do_unlink=True)
        bpy.data.meshes.remove(old_me)
    right, away = np.asarray(camera["right"]), np.asarray(camera["away"])
    # Boxes of a 1.8 m person: x0, x1, z0, z1 (legs, trunk, arms, neck, head).
    boxes = [(-0.15, -0.02, 0.0, 0.86), (0.02, 0.15, 0.0, 0.86), (-0.17, 0.17, 0.86, 1.48), (-0.27, -0.19, 0.74, 1.46),
             (0.19, 0.27, 0.74, 1.46), (-0.05, 0.05, 1.48, 1.56), (-0.09, 0.09, 1.56, 1.80)]
    k = float(figure_m) / 1.80
    foot = right * (-camera["axis_px"] / camera["px_per_m"] - 0.45 * k) + away * float(plane_offset)
    verts, faces = [], []
    for x0, x1, z0, z1 in boxes:
        faces.append(tuple(range(len(verts), len(verts) + 4)))
        for x, z in ((x0, z0), (x1, z0), (x1, z1), (x0, z1)):
            verts.append(tuple((foot + right * x * k + np.array([0.0, 0.0, z * k])).tolist()))
    me = bpy.data.meshes.new(name)
    me.from_pydata(verts, [], faces)
    obj = bpy.data.objects.new(name, me)
    (collection or _ensure_collection()).objects.link(obj)
    return obj


# ---- elevation & sheet -----------------------------------------------------
def elevation(
    image,
    height_m=None,
    yaw=0.0,
    rect=None,
    px_per_m=None,
    axis_px=None,
    ground_px=None,
    name="elevation",
    bg=None,
    bg_tol=0.02,
    masks=None,
    part_colors=None,
    part_tol=0.06,
    part_grow=0,
    part_ink=None,
    planes=True,
    plane_offset=2.0,
    cam_dist=10.0,
    figure_m=None,
    _loaded=None,
    _base_dir=None,
):
    """Build one orthographic reference view (mask, camera, optional Blender plane + camera).
    Used for both architectural elevations (#371) and character model sheets (#390).
    Without `px_per_m`, `axis_px` and `ground_px` the drawing itself says them: its height
    is `height_m`, its lowest pixel is the ground, the middle of its rows is the axis.
    `figure_m=1.8` stands a flat person of that height beside a building's plane.
    The paper's color must not be used inside the drawing: it would be a hole."""
    image_path = os.path.abspath(os.fspath(image)) if isinstance(image, (str, os.PathLike)) else None
    if _loaded is not None:
        full_rgba, has_alpha = _loaded
    else:
        full_rgba, has_alpha = _load_image(image)
    full_h, full_w = full_rgba.shape[:2]

    if rect is not None:
        rx, ry, rw, rh = [int(x) for x in rect]
        rgba = full_rgba[ry:ry + rh, rx:rx + rw]
    else:
        rx, ry, rw, rh = 0, 0, full_w, full_h
        rgba = full_rgba
    h, w = rgba.shape[:2]

    fg, bg_rgb = _foreground_mask(rgba, has_alpha, bg=bg, bg_tol=bg_tol)
    ys, xs = np.nonzero(fg)
    if ys.size == 0:
        raise ValueError(f"elevation {name!r}: empty foreground mask (check bg/bg_tol)")
    y_min, y_max = int(ys.min()), int(ys.max())
    x_min, x_max = int(xs.min()), int(xs.max())

    if px_per_m is None:
        if height_m is None or float(height_m) <= 0.0:
            raise ValueError(f"elevation {name!r}: give height_m or px_per_m")
        px_per_m = (y_max - y_min + 1.0) / float(height_m)
    else:
        px_per_m = float(px_per_m)

    if ground_px is None:
        ground_local = float(y_max + 1.0)
    else:
        ground_local = float(ground_px) - float(ry)

    if axis_px is None:
        # Median of row midpoints: exact on symmetric shapes, robust to a side pouch or hair lock.
        row_mids = []
        for r in range(y_min, y_max + 1):
            cols = np.flatnonzero(fg[r])
            if cols.size:
                row_mids.append(0.5 * (cols[0] + cols[-1] + 1.0))
        axis_local = float(np.median(row_mids)) if row_mids else 0.5 * (x_min + x_max + 1.0)
    else:
        axis_local = float(axis_px) - float(rx)

    camera = _make_camera_dict(name, yaw, w, h, px_per_m, axis_local, ground_local, (rx, ry, w, h), cam_dist=cam_dist)
    base_dir = _base_dir or (os.path.dirname(image_path) if image_path else None)
    pmasks = _part_masks(
        rgba, fg, (rx, ry, w, h), full_rgba.shape,
        masks=masks, part_colors=part_colors, part_tol=part_tol, part_grow=part_grow, part_ink=part_ink, base_dir=base_dir,
    )

    plane_obj = cam_obj = figure_obj = None
    if planes:
        col = _ensure_collection()
        cam_obj = _create_camera_obj(camera, collection=col)
        plane_obj = _create_plane_obj(camera, image_path, full_w, full_h, plane_offset=plane_offset, collection=col)
        if figure_m:
            figure_obj = _create_figure_obj(camera, figure_m, plane_offset, collection=col)

    return {
        "name": str(name),
        "image_path": image_path,
        "image": rgba[:, :, :3].copy(),
        "mask": fg,
        "masks": pmasks,
        "camera": camera,
        "plane": plane_obj,
        "camera_obj": cam_obj,
        "figure": figure_obj,
        "bg": bg_rgb,
    }


def model_sheet(
    path_json_or_image,
    views=None,
    height_m=None,
    planes=True,
    bg=None,
    bg_tol=None,
    part_colors=None,
    part_tol=0.06,
    masks=None,
    plane_offset=2.0,
    cam_dist=10.0,
):
    """Load a multi-view model sheet from sheet.json or a plain image + view specs.
    Built on `elevation`."""
    meta = {}
    json_path = None
    base_dir = None

    if isinstance(path_json_or_image, dict):
        meta = dict(path_json_or_image)
        img_src = meta.get("image")
        base_dir = meta.get("base_dir")
        if isinstance(img_src, (str, os.PathLike)) and base_dir and not os.path.isabs(os.fspath(img_src)):
            img_src = os.path.join(base_dir, os.fspath(img_src))
    elif isinstance(path_json_or_image, (str, os.PathLike)) and str(path_json_or_image).lower().endswith(".json"):
        json_path = os.path.abspath(os.fspath(path_json_or_image))
        base_dir = os.path.dirname(json_path)
        with open(json_path, "r", encoding="utf-8") as f:
            meta = json.load(f)
        img_rel = meta["image"]
        img_src = img_rel if os.path.isabs(img_rel) else os.path.join(base_dir, img_rel)
    else:
        img_src = path_json_or_image
        if isinstance(img_src, (str, os.PathLike)):
            img_src = os.path.abspath(os.fspath(img_src))
            base_dir = os.path.dirname(img_src)

    if height_m is None:
        height_m = meta.get("height_m")
    shared_ppm = meta.get("px_per_m")
    if bg is None:
        bg = meta.get("bg")
    if bg_tol is None:
        bg_tol = meta.get("bg_tol", 0.02)
    if part_colors is None:
        part_colors = meta.get("part_colors")
    if masks is None:
        masks = meta.get("masks")

    view_specs = views if views is not None else meta.get("views")
    loaded = _load_image(img_src)
    if not view_specs:
        view_specs = [{"name": "front", "yaw": 0.0}]

    view_dict = {}
    view_order = []
    for i, vs in enumerate(view_specs):
        vname = vs.get("name", f"view_{i}")
        yaw = vs.get("azimuth_deg", vs.get("yaw_deg", vs.get("yaw", 0.0)))
        rect = vs.get("rect_px", vs.get("rect"))
        v_ppm = vs.get("px_per_m", shared_ppm)
        v_masks = dict(masks or {})
        if vs.get("masks"):
            v_masks.update(vs["masks"])
        v_pcols = dict(part_colors or {})
        if vs.get("part_colors"):
            v_pcols.update(vs["part_colors"])
        v = elevation(
            img_src,
            height_m=height_m,
            yaw=yaw,
            rect=rect,
            px_per_m=v_ppm,
            axis_px=vs.get("axis_px"),
            ground_px=vs.get("ground_px"),
            name=vname,
            bg=vs.get("bg", bg),
            bg_tol=vs.get("bg_tol", bg_tol),
            masks=v_masks or None,
            part_colors=v_pcols or None,
            part_tol=vs.get("part_tol", meta.get("part_tol", part_tol)),
            part_grow=vs.get("part_grow", meta.get("part_grow", 0)),
            part_ink=vs.get("part_ink", meta.get("part_ink")),
            planes=planes,
            plane_offset=plane_offset,
            cam_dist=cam_dist,
            _loaded=loaded,
            _base_dir=base_dir,
        )
        view_dict[vname] = v
        view_order.append(vname)

    lm_raw = meta.get("landmarks", {})
    lm_out = {}
    for k, val in lm_raw.items():
        if isinstance(val, dict):
            entry = dict(val)
            entry.setdefault("loose", False)
            lm_out[k] = entry
        else:
            lm_out[k] = {"point_m": [float(c) for c in val], "loose": False}

    out = {
        "path": json_path or (img_src if isinstance(img_src, str) else None),
        "json_path": json_path,
        "image_path": img_src if isinstance(img_src, str) else None,
        "height_m": float(height_m) if height_m is not None else None,
        "px_per_m": float(shared_ppm) if shared_ppm is not None else None,
        "views": view_dict,
        "view_order": view_order,
        "cameras": {k: view_dict[k]["camera"] for k in view_order},
        "landmarks": lm_out,
    }
    landmarks(out)  # marks in two views become points
    return out


def save_cameras(sheet_or_cams, path):
    """Save orthographic cameras from a sheet or dict to JSON."""
    if isinstance(sheet_or_cams, dict) and "cameras" in sheet_or_cams:
        payload = {
            "version": 1,
            "height_m": sheet_or_cams.get("height_m"),
            "view_order": list(sheet_or_cams.get("view_order", sheet_or_cams["cameras"].keys())),
            "cameras": sheet_or_cams["cameras"],
        }
    elif isinstance(sheet_or_cams, dict) and "ortho_scale" in sheet_or_cams:
        nm = sheet_or_cams.get("name", "camera")
        payload = {"version": 1, "view_order": [nm], "cameras": {nm: sheet_or_cams}}
    else:
        payload = {"version": 1, "view_order": list(sheet_or_cams.keys()), "cameras": dict(sheet_or_cams)}
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps(_to_jsonable(payload), indent=2) + "\n")
    return os.path.abspath(path)


def load_cameras(path, create_objects=False):
    """Load cameras saved by `save_cameras`. Returns {view_name: camera_dict}."""
    with open(path, "r", encoding="utf-8") as f:
        data = json.load(f)
    cams = data.get("cameras", data)
    order = data.get("view_order", list(cams.keys()))
    out = {k: cams[k] for k in order if k in cams}
    for k, v in cams.items():
        if k not in out:
            out[k] = v
    if create_objects:
        col = _ensure_collection()
        for cam in out.values():
            _create_camera_obj(cam, collection=col)
    return out


# ---- landmarks & triangulation ---------------------------------------------
def _mark_to_local(mark, cam):
    """A mark is in the whole image's pixels, like axis_px and ground_px in sheet.json."""
    return float(mark[0]) - cam["rect_px"][0], float(mark[1]) - cam["rect_px"][1]


def triangulate(sheet_obj, marks_by_view, tol_m=0.015):
    """Triangulate a 3D point from marks `{view_name: (u_px, v_px)}` in 2+ views, in the
    pixels of the whole sheet image. Two views share only the height; a third checks x and y.
    Reports agreement across views and names any view that disagrees."""
    if len(marks_by_view) < 2:
        raise ValueError("triangulate requires marks in at least two views")
    views = sheet_obj["views"]
    A = []
    b = []
    zs = {}
    ss = {}
    cams = {}
    for vname, pt in marks_by_view.items():
        if vname not in views:
            raise KeyError(f"unknown view {vname!r}")
        cam = views[vname]["camera"]
        cams[vname] = cam
        u, v = _mark_to_local(pt, cam)
        ppm = float(cam["px_per_m"])
        s = (u - cam["axis_px"]) / ppm
        z = (cam["ground_px"] - v) / ppm
        r = cam["right"]
        A.append([r[0], r[1]])
        b.append(s)
        ss[vname] = s
        zs[vname] = z

    A_arr = np.asarray(A, dtype=np.float64)
    b_arr = np.asarray(b, dtype=np.float64)
    # Check conditioning: opposite views (e.g. 0 deg and 180 deg) are collinear.
    svals = np.linalg.svd(A_arr, compute_uv=False)
    if len(svals) < 2 or svals[1] < 1e-4:
        raise ValueError("triangulate: views are collinear (need non-opposite angles, e.g. front + side)")
    xy, _, _, _ = np.linalg.lstsq(A_arr, b_arr, rcond=None)
    z_vals = list(zs.values())
    z_est = float(np.median(z_vals)) if len(z_vals) >= 3 else float(np.mean(z_vals))
    pt3 = [float(xy[0]), float(xy[1]), z_est]

    per_view = {}
    issues = []
    for vname, cam in cams.items():
        r = cam["right"]
        ds = ss[vname] - (r[0] * xy[0] + r[1] * xy[1])
        dz = zs[vname] - z_est
        err = math.hypot(ds, dz)
        per_view[vname] = {"error_m": err, "ds_m": ds, "dz_m": dz, "z_m": zs[vname]}
        if err > tol_m:
            parts = []
            if abs(dz) > tol_m * 0.5:
                parts.append(f"z {dz * 100:+.1f} cm")
            if abs(ds) > tol_m * 0.5:
                parts.append(f"x/y {ds * 100:+.1f} cm")
            issues.append(f"{vname} disagrees by {err * 100:.1f} cm ({', '.join(parts) or 'residual'})")

    max_err = max(v["error_m"] for v in per_view.values())
    z_spread = max(z_vals) - min(z_vals)
    z_tol = tol_m if len(z_vals) == 2 else tol_m * 2.0
    ok = max_err <= tol_m and z_spread <= z_tol
    if z_spread > z_tol and (len(z_vals) == 2 or not issues):  # of two, nobody can say which is wrong
        issues = []
        v_hi = max(zs, key=zs.get)
        v_lo = min(zs, key=zs.get)
        issues.append(f"{v_hi} vs {v_lo} height differs by {z_spread * 100:.1f} cm")
    return {
        "point_m": pt3,
        "ok": bool(ok),
        "max_error_m": float(max_err),
        "z_spread_m": float(z_spread),
        "per_view": per_view,
        "issues": issues,
        "message": "; ".join(issues) if issues else "ok",
    }


def _sidecar_json_path(sheet_obj, path=None):
    if path is not None:
        return os.path.abspath(os.fspath(path))
    if sheet_obj.get("json_path"):
        return sheet_obj["json_path"]
    if sheet_obj.get("image_path"):
        return os.path.splitext(sheet_obj["image_path"])[0] + ".json"
    return None


def landmarks(sheet_obj, updates=None, write=False, path=None, tol_m=0.015):
    """Read and optionally update/write named landmarks kept as JSON beside the sheet.
    Entries with `views: {view_name: [u, v]}` (pixels of the sheet's image) in two views or
    more are triangulated to `point_m`, and `triangulation` says whether the marks agree.
    `loose: true` marks a point the drawing cheats on: reported, never failed."""
    sidecar = _sidecar_json_path(sheet_obj, path)
    file_data = {}
    if sidecar and os.path.exists(sidecar):
        with open(sidecar, "r", encoding="utf-8") as f:
            file_data = json.load(f)
        if not sheet_obj.get("landmarks") and file_data.get("landmarks"):
            sheet_obj["landmarks"] = {
                k: (dict(v, loose=v.get("loose", False)) if isinstance(v, dict)
                    else {"point_m": [float(c) for c in v], "loose": False})
                for k, v in file_data["landmarks"].items()
            }

    lm = sheet_obj.setdefault("landmarks", {})
    if updates:
        for name, spec in updates.items():
            if isinstance(spec, dict):
                entry = dict(spec)
                entry.setdefault("loose", False)
                lm[name] = entry
            else:
                lm[name] = {"point_m": [float(c) for c in spec], "loose": False}
    for entry in lm.values():
        if len(entry.get("views") or {}) >= 2:
            try:
                tri = triangulate(sheet_obj, entry["views"], tol_m=tol_m)
            except ValueError as e:  # front and back alone say no depth
                entry["triangulation"] = {"ok": False, "max_error_m": 0.0, "message": str(e)}
                continue
            entry.setdefault("point_m", tri["point_m"])
            entry["triangulation"] = {k: tri[k] for k in ("ok", "max_error_m", "message")}

    if write:
        if not sidecar:
            raise ValueError("landmarks(write=True): give path or load sheet from a file")
        if not file_data:
            file_data = {
                "image": os.path.basename(sheet_obj["image_path"]) if sheet_obj.get("image_path") else "",
                "height_m": sheet_obj.get("height_m"),
                "px_per_m": sheet_obj.get("px_per_m"),
                "views": [
                    {
                        "name": v["name"],
                        "azimuth_deg": v["camera"]["azimuth_deg"],
                        "rect_px": v["camera"]["rect_px"],
                        "axis_px": v["camera"]["axis_px"] + v["camera"]["rect_px"][0],
                        "ground_px": v["camera"]["ground_px"] + v["camera"]["rect_px"][1],
                    }
                    for v in sheet_obj["views"].values()
                ],
            }
        clean_lm = {}
        for k, v in lm.items():
            rec = {"loose": bool(v.get("loose", False))}
            if "point_m" in v:
                rec = {"point_m": [round(float(c), 6) for c in v["point_m"]], **rec}
            if "views" in v:
                rec["views"] = {vn: [float(p[0]), float(p[1])] for vn, p in v["views"].items()}
            clean_lm[k] = rec
        file_data["landmarks"] = clean_lm
        os.makedirs(os.path.dirname(sidecar), exist_ok=True)
        with open(sidecar, "w", encoding="utf-8", newline="\n") as f:
            f.write(json.dumps(_to_jsonable(file_data), indent=2) + "\n")
    return lm


# ---- sheet_check -----------------------------------------------------------
_CHECK_LANDMARKS = (
    "skull_top", "top", "chin", "shoulder_l", "shoulders", "elbow_l", "elbow",
    "wrist_l", "wrist", "hip_l", "hips", "knee_l", "knee", "ankle_l", "toe_l", "feet",
)


def _symmetry_stats(mask, axis_px, px_per_m):
    """Measure left/right symmetry about axis_px for front/back views."""
    h, w = mask.shape
    ys = np.flatnonzero(mask.any(axis=1))
    if ys.size == 0:
        return 0.0, 0.0
    mids = []
    for r in ys:
        cols = np.flatnonzero(mask[r])
        mids.append(0.5 * (cols[0] + cols[-1] + 1.0) - axis_px)
    med_offset_m = float(np.median(mids)) / px_per_m

    # Mirror pixel centers around axis_px: mirrored col = round(2 * axis_px - 1 - c)
    c = np.arange(w, dtype=np.float64)
    mc = np.rint(2.0 * axis_px - 1.0 - c).astype(np.int32)
    valid = (mc >= 0) & (mc < w)
    mir = np.zeros_like(mask)
    mir[:, valid] = mask[:, mc[valid]]
    inter = int(np.count_nonzero(mask & mir))
    union = int(np.count_nonzero(mask | mir))
    sym_iou = inter / union if union > 0 else 1.0
    return med_offset_m, float(sym_iou)


def _nearest_mask_dist_px(mask, u, v, radius_px=32):
    """Distance in pixels from (u, v) to nearest True pixel in mask (0 if inside)."""
    h, w = mask.shape
    ci, ri = int(round(u - 0.5)), int(round(v - 0.5))
    if 0 <= ri < h and 0 <= ci < w and mask[ri, ci]:
        return 0.0
    r0, r1 = max(0, ri - radius_px), min(h, ri + radius_px + 1)
    c0, c1 = max(0, ci - radius_px), min(w, ci + radius_px + 1)
    sub = mask[r0:r1, c0:c1]
    ys, xs = np.nonzero(sub)
    if ys.size == 0:
        return float(radius_px + 1)
    d2 = (xs + c0 + 0.5 - u) ** 2 + (ys + r0 + 0.5 - v) ** 2
    return float(math.sqrt(float(d2.min())))


def sheet_check(
    sheet_obj,
    scale_tol=0.025,
    height_tol_m=0.020,
    ground_tol_m=0.015,
    sym_tol_m=0.025,
    sym_iou_min=0.82,
    landmark_tol_m=0.025,
):
    """Check whether a model sheet's views agree in scale, height, ground, symmetry
    and landmark heights. Names every view that disagrees and by how much."""
    views = sheet_obj["views"]
    order = sheet_obj.get("view_order", list(views.keys()))
    findings = []
    bad_views = []

    def fail(vname, msg):
        findings.append(msg)
        for v in [vname] if isinstance(vname, str) else vname:
            if v not in bad_views:
                bad_views.append(v)

    vstats = {}
    for vname in order:
        v = views[vname]
        cam = v["camera"]
        mask = v["mask"]
        ppm = float(cam["px_per_m"])
        gr = float(cam["ground_px"])
        ax = float(cam["axis_px"])
        ys = np.flatnonzero(mask.any(axis=1))
        if ys.size == 0:
            fail(vname, f"{vname}: empty foreground mask")
            vstats[vname] = {"top_m": 0.0, "bottom_m": 0.0, "height_m": 0.0, "px_per_m": ppm}
            continue
        y_min, y_max = int(ys[0]), int(ys[-1])
        top_m = (gr - y_min) / ppm
        bottom_m = (gr - (y_max + 1.0)) / ppm
        height_m = top_m - bottom_m
        yaw_mod = abs(float(cam["yaw_deg"]) % 180.0)
        is_fb = min(yaw_mod, 180.0 - yaw_mod) < 5.0
        axis_off = sym_iou = None
        if is_fb:
            axis_off, sym_iou = _symmetry_stats(mask, ax, ppm)
        vstats[vname] = {
            "top_m": float(top_m),
            "bottom_m": float(bottom_m),
            "height_m": float(height_m),
            "px_per_m": float(ppm),
            "axis_offset_m": axis_off,
            "symmetry_iou": sym_iou,
        }

    # 1. Ground check per view (feet should sit at z = 0).
    for vname in order:
        bm = vstats[vname]["bottom_m"]
        if abs(bm) > ground_tol_m:
            where = "above" if bm > 0 else "below"
            fail(vname, f"{vname}: feet {abs(bm) * 100:.1f} cm {where} ground")

    # 2. Scale (px_per_m), total height and top height across views.
    if len(order) == 2:  # they disagree, and nobody can say which one is wrong
        a, b = order
        for key, tol, what, k, unit in (("px_per_m", scale_tol * vstats[a]["px_per_m"], "scale", 1.0, "px/m"),
                                        ("height_m", height_tol_m, "total height", 100.0, "cm"),
                                        ("top_m", height_tol_m, "top height", 100.0, "cm")):
            d = vstats[b][key] - vstats[a][key]
            if abs(d) > tol:
                pct = 100.0 * d / vstats[a][key] if vstats[a][key] else 0.0
                fail((a, b), f"{a} and {b} disagree: {what} of {b} is {d * k:+.1f} {unit} ({pct:+.1f}%)")
                break
    elif len(order) >= 3:  # the odd one out is the one away from the middle value
        heights = [vstats[v]["height_m"] for v in order]
        tops = [vstats[v]["top_m"] for v in order]
        ppms = [vstats[v]["px_per_m"] for v in order]
        ref_h = float(np.median(heights))
        ref_top = float(np.median(tops))
        ref_ppm = float(np.median(ppms))

        for vname in order:
            st = vstats[vname]
            # Check scale (px_per_m) discrepancy (catches per-view auto-scaled sheets).
            ppm_ratio = (st["px_per_m"] - ref_ppm) / ref_ppm if ref_ppm > 0 else 0.0
            if abs(ppm_ratio) > scale_tol:
                fail(
                    vname,
                    f"{vname}: scale {st['px_per_m']:.1f} px/m differs from {ref_ppm:.1f} px/m by {ppm_ratio * 100:+.1f}%",
                )
            # Check total height discrepancy (catches shared-ppm sheets with a scaled view).
            dh = st["height_m"] - ref_h
            h_ratio = dh / ref_h if ref_h > 0 else 0.0
            if abs(h_ratio) > scale_tol or abs(dh) > height_tol_m:
                fail(
                    vname,
                    f"{vname}: total height {st['height_m']:.3f} m differs from {ref_h:.3f} m by {dh * 100:+.1f} cm ({h_ratio * 100:+.1f}%)",
                )
            elif abs(st["top_m"] - ref_top) > height_tol_m:
                dt = st["top_m"] - ref_top
                fail(vname, f"{vname}: top height {st['top_m']:.3f} m differs from {ref_top:.3f} m by {dt * 100:+.1f} cm")

    # 3. Symmetry on front/back views, and front vs back width agreement.
    for vname in order:
        st = vstats[vname]
        if st.get("axis_offset_m") is not None:
            if abs(st["axis_offset_m"]) > sym_tol_m:
                fail(vname, f"{vname}: silhouette center offset {st['axis_offset_m'] * 100:+.1f} cm from axis")
            if st["symmetry_iou"] is not None and st["symmetry_iou"] < sym_iou_min:
                fail(vname, f"{vname}: left/right symmetry IoU {st['symmetry_iou']:.3f} below {sym_iou_min:.2f}")

    # 4. Landmark checks: per-view 2D mark height agreement + 3D projection into each mask.
    lm_report = {}
    lms = sheet_obj.get("landmarks", {})
    fb_views = [v for v in order if min(abs(views[v]["camera"]["yaw_deg"] % 180.0), 180.0 - abs(views[v]["camera"]["yaw_deg"] % 180.0)) < 5.0]
    for name, entry in lms.items():
        loose = bool(entry.get("loose", False))
        rec = {"loose": loose, "ok": True, "z_by_view": {}, "spread_m": 0.0}
        if "views" in entry and entry["views"]:
            for vname, uv in entry["views"].items():
                if vname in views:
                    cam = views[vname]["camera"]
                    rec["z_by_view"][vname] = float((cam["ground_px"] - _mark_to_local(uv, cam)[1]) / cam["px_per_m"])
            if len(rec["z_by_view"]) >= 2:
                vals = list(rec["z_by_view"].values())
                ref_z = float(np.median(vals))
                rec["spread_m"] = float(max(vals) - min(vals))
                for vname, zv in rec["z_by_view"].items():
                    dz = zv - ref_z
                    if abs(dz) > landmark_tol_m:
                        rec["ok"] = False
                        if not loose:
                            fail(vname, f"{vname}: landmark {name} height {zv:.3f} m differs by {dz * 100:+.1f} cm")
        elif "point_m" in entry:
            pt = entry["point_m"]
            rec["point_m"] = pt
            # Verify the projected landmark lands on or near the foreground mask in every view.
            for vname in order:
                v = views[vname]
                cam = v["camera"]
                u, pv, _ = project_point(pt, cam)
                d_m = _nearest_mask_dist_px(v["mask"], u, pv, radius_px=max(24, int(cam["px_per_m"] * 0.12))) / cam["px_per_m"]
                rec["z_by_view"][vname] = float(pt[2])
                if d_m > landmark_tol_m:
                    rec["ok"] = False
                    if not loose:
                        fail(vname, f"{vname}: landmark {name} is {d_m * 100:.1f} cm outside the drawing silhouette")
        lm_report[name] = rec

    # Cross-check front/back widths at standard heights if both front and back are present.
    if len(fb_views) >= 2:
        va, vb = fb_views[0], fb_views[1]
        already = [v for v in (va, vb) if v in bad_views]  # its scale explains its widths
        z_checks = {}
        for k in _CHECK_LANDMARKS:
            if k in lms and "point_m" in lms[k] and not lms[k].get("loose", False):
                z_checks[k] = float(lms[k]["point_m"][2])
        for k, z in z_checks.items():
            # Skip extremities right at 0 or skull_top where 1px rounding varies.
            if z <= 0.04 or (sheet_obj.get("height_m") and z >= sheet_obj["height_m"] - 0.02):
                continue
            wa = _total_row_width_m(views[va]["mask"], views[va]["camera"], z)
            wb = _total_row_width_m(views[vb]["mask"], views[vb]["camera"], z)
            if wa is not None and wb is not None and abs(wa - wb) > max(landmark_tol_m, 0.030):
                fail(already or (va, vb), f"{va}/{vb}: width at {k} (z={z:.2f} m) differs by {(wb - wa) * 100:+.1f} cm")

    ok = len(findings) == 0
    summary = "sheet_check ok" if ok else f"sheet_check failed ({len(findings)}): " + "; ".join(findings[:3])
    return {
        "ok": ok,
        "summary": summary,
        "findings": findings,
        "bad_views": bad_views,
        "views": vstats,
        "landmarks": lm_report,
        "numbers": {"views": vstats, "bad_views": bad_views, "finding_count": len(findings)},
    }


def _total_row_width_m(mask, camera, z_m):
    """Total foreground span (x_max - x_min + 1) in meters at height z_m."""
    h = mask.shape[0]
    row = int(round(camera["ground_px"] - z_m * camera["px_per_m"] - 0.5))
    if row < 0 or row >= h:
        return None
    cols = np.flatnonzero(mask[row])
    if cols.size == 0:
        return None
    return float(cols[-1] - cols[0] + 1) / float(camera["px_per_m"])


# ---- exact vectorised orthographic rasteriser ------------------------------
def _normalize_objs(objs):
    if objs is None:
        return []
    if isinstance(objs, (str, bpy.types.Object)):
        objs = [objs]
    out = []
    for o in objs:
        obj = bpy.data.objects[o] if isinstance(o, str) else o
        if obj.type == 'MESH':
            out.append(obj)
    return out


def _read_mesh_attribute(me, attr_name, tri_verts, tri_polys, tri_loops):
    """Read a Blender mesh attribute mapped onto loop triangles: (domain, data)."""
    attr = me.attributes.get(attr_name)
    if attr is None:
        return None, None
    dtype = attr.data_type
    n = len(attr.data)
    if dtype in ('INT', 'INT8', 'BOOLEAN'):
        raw = np.empty(n, dtype=np.int32)
        attr.data.foreach_get("value", raw)
        ch = 1
    elif dtype == 'FLOAT':
        raw = np.empty(n, dtype=np.float32)
        attr.data.foreach_get("value", raw)
        ch = 1
    elif dtype in ('FLOAT_VECTOR', 'FLOAT2'):
        ch = 2 if dtype == 'FLOAT2' else 3
        raw = np.empty(n * ch, dtype=np.float32)
        attr.data.foreach_get("vector", raw)
        raw = raw.reshape(n, ch)
    elif dtype in ('FLOAT_COLOR', 'BYTE_COLOR'):
        ch = 4
        raw = np.empty(n * 4, dtype=np.float32)
        attr.data.foreach_get("color", raw)
        raw = raw.reshape(n, 4)
    else:
        return None, None

    dom = attr.domain
    if dom == 'FACE':
        return 'FACE', raw[tri_polys]
    if dom == 'POINT':
        return 'VERTEX', raw[tri_verts]
    if dom == 'CORNER':
        return 'VERTEX', raw[tri_loops]
    return None, None


def raster(objs, camera, attributes=None, backface_cull=False, chunk_pixels=1_200_000):
    """Exact vectorised orthographic triangle rasteriser at pixel centers (col+0.5, row+0.5).
    Evaluates modifiers/armatures via Blender's depsgraph.
    Returns {mask, depth, object_id, objects, attributes, camera}."""
    obj_list = _normalize_objs(objs)
    w, h = int(camera["resolution"][0]), int(camera["resolution"][1])
    ppm = float(camera["px_per_m"])
    ax = float(camera["axis_px"])
    gr = float(camera["ground_px"])
    right = np.asarray(camera["right"], dtype=np.float64)
    away = np.asarray(camera["away"], dtype=np.float64)
    attr_names = list(attributes) if attributes else []

    depth = np.full(h * w, np.inf, dtype=np.float64)
    obj_id = np.zeros(h * w, dtype=np.int32)
    want_attrs = bool(attr_names)
    tri_id_buf = np.full(h * w, -1, dtype=np.int32) if want_attrs else None
    bary_buf = np.zeros((h * w, 3), dtype=np.float32) if want_attrs else None

    depsgraph = bpy.context.evaluated_depsgraph_get()
    all_u = []
    all_v = []
    all_d = []
    all_oid = []
    for aname in attr_names:  # a misspelt name must not come back as zeros
        if not any(aname in o.evaluated_get(depsgraph).data.attributes for o in obj_list):
            raise KeyError(f"raster: no object has the attribute {aname!r}")
    attr_store = {name: [] for name in attr_names}
    attr_meta = {}

    for oid, obj in enumerate(obj_list, start=1):
        eval_obj = obj.evaluated_get(depsgraph)
        me = eval_obj.to_mesh()
        try:
            nv = len(me.vertices)
            if nv == 0:
                continue
            me.calc_loop_triangles()
            nt = len(me.loop_triangles)
            if nt == 0:
                continue
            co = np.empty(nv * 3, dtype=np.float64)
            me.vertices.foreach_get("co", co)
            co = co.reshape(nv, 3)
            mat = np.asarray(eval_obj.matrix_world, dtype=np.float64)
            world = co @ mat[:3, :3].T + mat[:3, 3]

            tv = np.empty(nt * 3, dtype=np.int32)
            me.loop_triangles.foreach_get("vertices", tv)
            tv = tv.reshape(nt, 3)

            pts = world[tv]  # (nt, 3, 3)
            u = (pts @ right) * ppm + ax
            v = gr - pts[:, :, 2] * ppm
            d = pts @ away
            all_u.append(u)
            all_v.append(v)
            all_d.append(d)
            all_oid.append(np.full(nt, oid, dtype=np.int32))

            if want_attrs:
                tp = np.empty(nt, dtype=np.int32)
                me.loop_triangles.foreach_get("polygon_index", tp)
                tl = np.empty(nt * 3, dtype=np.int32)
                me.loop_triangles.foreach_get("loops", tl)
                tl = tl.reshape(nt, 3)
                for aname in attr_names:
                    dom, data = _read_mesh_attribute(me, aname, tv, tp, tl)
                    attr_store[aname].append((nt, dom, data))
                    # One object may keep it per face and another per corner: corners hold both.
                    if dom is not None and (aname not in attr_meta or (dom, attr_meta[aname][0]) == ('VERTEX', 'FACE')):
                        attr_meta[aname] = (dom, data.dtype, data.shape[1:] if dom == 'FACE' else data.shape[2:])
        finally:
            eval_obj.to_mesh_clear()

    if not all_u:
        empty_attrs = {a: np.zeros((h, w), dtype=np.float32) for a in attr_names}
        return {
            "mask": np.zeros((h, w), dtype=bool),
            "depth": np.full((h, w), np.inf, dtype=np.float32),
            "object_id": np.zeros((h, w), dtype=np.int32),
            "objects": [o.name for o in obj_list],
            "attributes": empty_attrs,
            "camera": camera,
        }

    u = np.concatenate(all_u, axis=0)
    v = np.concatenate(all_v, axis=0)
    d = np.concatenate(all_d, axis=0)
    oid_arr = np.concatenate(all_oid, axis=0)
    nt_all = len(u)

    # Signed area in screen space (2x area).
    u0, u1, u2 = u[:, 0], u[:, 1], u[:, 2]
    v0, v1, v2 = v[:, 0], v[:, 1], v[:, 2]
    area2 = (u1 - u0) * (v2 - v0) - (v1 - v0) * (u2 - u0)

    # Pixel bounding boxes for pixel centers (c + 0.5, r + 0.5).
    x0 = np.maximum(0, np.ceil(np.minimum(np.minimum(u0, u1), u2) - 0.5).astype(np.int32))
    x1 = np.minimum(w - 1, np.floor(np.maximum(np.maximum(u0, u1), u2) - 0.5).astype(np.int32))
    y0 = np.maximum(0, np.ceil(np.minimum(np.minimum(v0, v1), v2) - 0.5).astype(np.int32))
    y1 = np.minimum(h - 1, np.floor(np.maximum(np.maximum(v0, v1), v2) - 0.5).astype(np.int32))

    valid_tri = (x0 <= x1) & (y0 <= y1) & (np.abs(area2) > 1e-10)
    if backface_cull:
        # In screen space (u right, v down), front-facing triangles have negative area2.
        valid_tri &= area2 < 0.0

    tri_indices = np.flatnonzero(valid_tri)
    if tri_indices.size > 0:
        bx0, bx1, by0, by1 = x0[tri_indices], x1[tri_indices], y0[tri_indices], y1[tri_indices]
        bw = (bx1 - bx0 + 1).astype(np.int64)
        bh = (by1 - by0 + 1).astype(np.int64)
        bb_area = bw * bh

        # Process triangles in memory-bounded chunks; split any huge triangle by row bands.
        i = 0
        n_valid = len(tri_indices)
        while i < n_valid:
            if bb_area[i] > chunk_pixels:
                ti = int(tri_indices[i])
                rows_per = max(1, int(chunk_pixels // max(1, int(bw[i]))))
                for ry in range(int(by0[i]), int(by1[i]) + 1, rows_per):
                    ry_end = min(int(by1[i]), ry + rows_per - 1)
                    _raster_batch(
                        np.array([ti], dtype=np.int32),
                        np.array([bx0[i]], dtype=np.int32),
                        np.array([ry], dtype=np.int32),
                        np.array([bw[i]], dtype=np.int64),
                        np.array([ry_end - ry + 1], dtype=np.int64),
                        u, v, d, area2, oid_arr, w, depth, obj_id, tri_id_buf, bary_buf,
                    )
                i += 1
                continue

            acc = 0
            j = i
            while j < n_valid and (j == i or acc + int(bb_area[j]) <= chunk_pixels):
                acc += int(bb_area[j])
                j += 1
            _raster_batch(
                tri_indices[i:j], bx0[i:j], by0[i:j], bw[i:j], bh[i:j],
                u, v, d, area2, oid_arr, w, depth, obj_id, tri_id_buf, bary_buf,
            )
            i = j

    mask = (obj_id > 0).reshape(h, w)
    out_attrs = {}
    if want_attrs:
        hit = tri_id_buf >= 0
        hit_t = tri_id_buf[hit]
        hit_b = bary_buf[hit]
        for aname in attr_names:
            if aname not in attr_meta:
                out_attrs[aname] = np.zeros((h, w), dtype=np.float32)
                continue
            dom, dt, extra = attr_meta[aname]
            parts = []
            for nt_p, pdom, pdata in attr_store[aname]:
                if pdata is not None:
                    parts.append(np.repeat(pdata[:, None], 3, axis=1) if pdom != dom else pdata)
                else:
                    sh = (nt_p,) + extra if dom == 'FACE' else (nt_p, 3) + extra
                    parts.append(np.zeros(sh, dtype=dt))
            full_attr = np.concatenate(parts, axis=0)
            out_shape = (h * w,) + extra
            buf = np.zeros(out_shape, dtype=dt if dom == 'FACE' else np.float32)
            if hit_t.size > 0:
                if dom == 'FACE':
                    buf[hit] = full_attr[hit_t]
                else:
                    vals = full_attr[hit_t].astype(np.float32)
                    if vals.ndim == 2:
                        buf[hit] = (vals * hit_b).sum(axis=1)
                    else:
                        buf[hit] = (vals * hit_b[:, :, None]).sum(axis=1)
            out_attrs[aname] = buf.reshape((h, w) + extra)

    return {
        "mask": mask,
        "depth": depth.astype(np.float32).reshape(h, w),
        "object_id": obj_id.reshape(h, w),
        "objects": [o.name for o in obj_list],
        "attributes": out_attrs,
        "camera": camera,
    }


def _raster_batch(t_idx, x0, y0, bw, bh, u, v, d, area2, oid_arr, w, depth, obj_id, tri_id_buf, bary_buf):
    bb = bw * bh
    total = int(bb.sum())
    if total == 0:
        return
    rep = np.repeat(np.arange(len(t_idx), dtype=np.int32), bb)
    # Every triangle's pixels row by row, counted from its box's corner.
    row_tri = np.repeat(np.arange(len(t_idx), dtype=np.int32), bh)
    row_dy = np.arange(len(row_tri)) - np.repeat(np.cumsum(bh) - bh, bh)
    row_w = bw[row_tri]
    dy = np.repeat(row_dy, row_w)
    dx = np.arange(total) - np.repeat(np.cumsum(row_w) - row_w, row_w)

    # The weights are linear in the pixel: their value at the corner and two slopes per triangle.
    cx, cy = x0 + 0.5, y0 + 0.5
    u0, u1, u2 = u[t_idx].T
    v0, v1, v2 = v[t_idx].T
    inv = 1.0 / area2[t_idx]
    c0 = ((u1 - cx) * (v2 - cy) - (v1 - cy) * (u2 - cx)) * inv
    c1 = ((u2 - cx) * (v0 - cy) - (v2 - cy) * (u0 - cx)) * inv
    w0 = c0[rep] + ((v1 - v2) * inv)[rep] * dx + ((u2 - u1) * inv)[rep] * dy
    w1 = c1[rep] + ((v2 - v0) * inv)[rep] * dx + ((u0 - u2) * inv)[rep] * dy
    w2 = 1.0 - w0 - w1

    eps = -1e-6
    inside = np.flatnonzero((w0 >= eps) & (w1 >= eps) & (w2 >= eps))
    if not inside.size:
        return

    px, py, ti = x0[rep[inside]] + dx[inside], y0[rep[inside]] + dy[inside], t_idx[rep[inside]]
    w0, w1, w2 = w0[inside], w1[inside], w2[inside]
    z = w0 * d[ti, 0] + w1 * d[ti, 1] + w2 * d[ti, 2]
    flat = py * w + px

    near = z < depth[flat]
    if not np.any(near):
        return
    flat, z, ti = flat[near], z[near], ti[near]
    w0, w1, w2 = w0[near], w1[near], w2[near]

    # Sort descending by z (and descending by ti for deterministic tie-breaking): nearest lands last.
    order = np.lexsort((-ti, -z))
    flat = flat[order]
    z = z[order]
    ti = ti[order]
    depth[flat] = z
    obj_id[flat] = oid_arr[ti]
    if tri_id_buf is not None:
        tri_id_buf[flat] = ti
        bary_buf[flat, 0] = w0[order]
        bary_buf[flat, 1] = w1[order]
        bary_buf[flat, 2] = w2[order]


def silhouette(objs, camera, backface_cull=False):
    """Exact orthographic boolean silhouette mask of `objs` from `camera`."""
    return raster(objs, camera, backface_cull=backface_cull)["mask"]


# ---- outline extraction & distance -----------------------------------------
def _outline(mask, valid=None):
    """1-pixel interior boundary of `mask` inside `valid` (never counts cut edges along ~valid)."""
    h, w = mask.shape
    filled = mask if valid is None else (mask | ~valid)
    inner = np.zeros_like(mask)
    if h > 2 and w > 2:
        inner[1:-1, 1:-1] = (
            filled[1:-1, 1:-1]
            & filled[:-2, 1:-1]
            & filled[2:, 1:-1]
            & filled[1:-1, :-2]
            & filled[1:-1, 2:]
        )
    active = mask if valid is None else (mask & valid)
    return active & ~inner


def _max_directed_outline_dist(src_edge, dst_edge):
    """Exact Euclidean max_{p in src} min_{q in dst} ||p - q|| in pixels, plus worst (u, v) in src."""
    sy, sx = np.nonzero(src_edge)
    dy, dx = np.nonzero(dst_edge)
    if sy.size == 0 or dy.size == 0:
        return None, None
    tree = mathutils.kdtree.KDTree(dy.size)
    for i, (x, y) in enumerate(zip(dx.tolist(), dy.tolist())):
        tree.insert((x, y, 0.0), i)
    tree.balance()
    best, best_pt = 0.0, (float(sx[0]) + 0.5, float(sy[0]) + 0.5)
    apart = ~dst_edge[sy, sx]  # a pixel on both outlines is at no distance
    for x, y in zip(sx[apart].tolist(), sy[apart].tolist()):
        d = tree.find((x, y, 0.0))[2]
        if d > best:
            best, best_pt = d, (x + 0.5, y + 0.5)
    return best, best_pt


# ---- landmark width & height measurement -----------------------------------
_BILATERAL_LABELS = {
    "shoulder_l": "shoulders",
    "shoulder_r": "shoulders",
    "hip_l": "hips",
    "hip_r": "hips",
}


def _spans_1d(row_bool):
    """List of (start_col, end_col_inclusive) contiguous True runs in a 1D bool array."""
    a = np.asarray(row_bool, dtype=np.int8)
    if not np.any(a):
        return []
    padded = np.concatenate([[0], a, [0]])
    diff = np.diff(padded)
    starts = np.flatnonzero(diff == 1)
    ends = np.flatnonzero(diff == -1) - 1
    return list(zip(starts.tolist(), ends.tolist()))


def _pick_width_span(mask, row, u_lm, axis_px, prefer_axis):
    """Measure span (width_px, start_col, end_col, contains_axis) at `row`."""
    h = mask.shape[0]
    if row < 0 or row >= h:
        return None
    spans = _spans_1d(mask[row])
    if not spans:
        return None

    def contains(sp, x):
        return sp[0] <= x <= sp[1] + 1.0

    axis_span = next((sp for sp in spans if contains(sp, axis_px)), None)
    if prefer_axis and axis_span is not None:
        return (axis_span[1] - axis_span[0] + 1.0, axis_span[0], axis_span[1], True)

    # Otherwise find span containing u_lm, or nearest to u_lm.
    lm_span = next((sp for sp in spans if contains(sp, u_lm)), None)
    if lm_span is None:
        lm_span = min(spans, key=lambda sp: min(abs(u_lm - (sp[0] + 0.5)), abs(u_lm - (sp[1] + 0.5))))
    return (lm_span[1] - lm_span[0] + 1.0, lm_span[0], lm_span[1], contains(lm_span, axis_px))


def _measure_landmark_width(draw_mask, mod_mask, valid, camera, lm_name, point_m):
    """Measure drawing and model width in cm at landmark's height.
    Returns (draw_cm, model_cm, uses_axis) or None if occluded/missing."""
    if lm_name in ("skull_top", "top"):  # a tip has a height and no width
        return None
    u_lm, v_lm, _ = project_point(point_m, camera)
    ppm = float(camera["px_per_m"])
    ax = float(camera["axis_px"])
    row = int(round(v_lm - 0.5))
    h = draw_mask.shape[0]
    if row < 0 or row >= h:
        return None

    # Check if this landmark sits in the drawing's axis-containing span.
    spans_d = _spans_1d(draw_mask[row])
    if not spans_d:
        return None
    axis_span_d = next((sp for sp in spans_d if sp[0] <= ax <= sp[1] + 1.0), None)
    is_center_lm = abs(float(point_m[0])) < 1e-3 or (
        axis_span_d is not None and axis_span_d[0] - 2.0 <= u_lm <= axis_span_d[1] + 3.0
    )

    sd = _pick_width_span(draw_mask, row, u_lm, ax, prefer_axis=is_center_lm)
    sm = _pick_width_span(mod_mask, row, u_lm, ax, prefer_axis=is_center_lm)
    if sd is None:
        return None
    # Nothing there, or only something else 10 cm away: the model lacks this part.
    if sm is None or max(sm[1] - sd[2], sd[1] - sm[2]) > 0.10 * ppm:
        sm = (0.0, sd[1], sd[2], sd[3])

    # If valid mask excludes either endpoint of the measured span, skip (occluded by hair/coat).
    if valid is not None:
        w = draw_mask.shape[1]
        for _, c0, c1, _ in (sd, sm):
            if not valid[row, max(0, c0 - 1)] or not valid[row, min(w - 1, c1 + 1)]:
                return None

    return (sd[0] / ppm * 100.0, sm[0] / ppm * 100.0, bool(sd[3]))


def _vertical_feature_at(mask, valid, col, v_lm, ppm, window_m=0.10):
    """Find a vertical silhouette feature (top edge, bottom edge, or thin run center)
    in column `col` near `v_lm`. Returns (kind, v_px) or None."""
    h, w = mask.shape
    if col < 0 or col >= w:
        return None
    spans = _spans_1d(mask[:, col])
    if not spans:
        return None
    win_px = window_m * ppm
    # Collect candidate edges within window: ("top", r0), ("bottom", r1 + 1.0), ("mid", 0.5*(r0+r1+1))
    # Prefer thin run midpoint for limb cross-sections (e.g. elbow/wrist on angled arms),
    # and explicit top/bottom edges for skull_top, chin, shoulder top, crotch, feet.
    best = None
    best_dist = win_px + 1.0
    for r0, r1 in spans:
        top_v = float(r0)
        bot_v = float(r1 + 1.0)
        mid_v = 0.5 * (top_v + bot_v)
        thickness_m = (bot_v - top_v) / ppm
        top_ok = valid is None or (r0 > 0 and valid[r0 - 1, col])
        bot_ok = valid is None or (r1 + 1 < h and valid[r1 + 1, col])
        cands = []
        if top_ok:
            cands.append(("top", top_v))
        if bot_ok:
            cands.append(("bottom", bot_v))
        if top_ok and bot_ok and thickness_m <= 0.14:
            cands.append(("mid", mid_v))
        for kind, vp in cands:
            dist = abs(vp - v_lm)
            if dist < best_dist:
                best_dist = dist
                best = (kind, vp)
    return best


def _match_vertical_feature(mask, valid, col, kind, ref_v, ppm, search_m=0.12):
    """Find the matching vertical feature `kind` in `mask` at column `col` nearest to `ref_v`."""
    h, w = mask.shape
    if col < 0 or col >= w:
        return None
    spans = _spans_1d(mask[:, col])
    if not spans:
        return None
    lim = search_m * ppm
    best_v = None
    best_dist = lim + 1.0
    for r0, r1 in spans:
        top_v = float(r0)
        bot_v = float(r1 + 1.0)
        top_ok = valid is None or (r0 > 0 and valid[r0 - 1, col])
        bot_ok = valid is None or (r1 + 1 < h and valid[r1 + 1, col])
        if kind == "top" and top_ok:
            vp = top_v
        elif kind == "bottom" and bot_ok:
            vp = bot_v
        elif kind == "mid" and top_ok and bot_ok:
            vp = 0.5 * (top_v + bot_v)
        else:
            continue
        dist = abs(vp - ref_v)
        if dist < best_dist:
            best_dist = dist
            best_v = vp
    return best_v


def _measure_landmark_height(draw_mask, mod_mask, valid, camera, lm_name, point_m):
    """Measure drawing and model height in cm for a landmark that sits on/near a
    vertical silhouette boundary in this view. Returns (draw_cm, model_cm) or None."""
    u_lm, v_lm, _ = project_point(point_m, camera)
    ppm = float(camera["px_per_m"])
    gr = float(camera["ground_px"])
    col = int(round(u_lm - 0.5))

    # Special global extremities: skull_top / top -> highest point near axis; feet -> lowest point.
    if lm_name in ("skull_top", "top"):
        # Measure top of silhouette within +-4 cm of u_lm (so an offset hair lock doesn't fool it).
        h, w = draw_mask.shape
        rad = max(2, int(round(0.04 * ppm)))
        c0, c1 = max(0, col - rad), min(w, col + rad + 1)
        d_sub = draw_mask[:, c0:c1] & (valid[:, c0:c1] if valid is not None else True)
        m_sub = mod_mask[:, c0:c1] & (valid[:, c0:c1] if valid is not None else True)
        dy, my = np.flatnonzero(d_sub.any(axis=1)), np.flatnonzero(m_sub.any(axis=1))
        if dy.size == 0 or my.size == 0:
            return None
        # Skip if top edge touches an excluded region (e.g. hair excluded).
        if valid is not None and (dy[0] > 0 and not np.all(valid[dy[0] - 1, c0:c1])):
            return None
        return ((gr - float(dy[0])) / ppm * 100.0, (gr - float(my[0])) / ppm * 100.0)

    feat = _vertical_feature_at(draw_mask, valid, col, v_lm, ppm, window_m=0.045)
    if feat is None:
        return None
    kind, vd = feat
    vm = _match_vertical_feature(mod_mask, valid, col, kind, vd, ppm, search_m=0.12)
    if vm is None:
        return None
    if kind == "mid":
        # On a sloping limb a step to the side also moves this middle up or down: say how far
        # the limb itself is from the drawn one, square to its way.
        row = int(round(v_lm - 0.5))
        sd = _pick_width_span(draw_mask, row, u_lm, 0.0, prefer_axis=False)
        sm = _pick_width_span(mod_mask, row, u_lm, 0.0, prefer_axis=False)
        if sd and sm and max(sd[0], sm[0]) <= 0.20 * ppm:
            du, dv = 0.5 * (sm[1] + sm[2] - sd[1] - sd[2]), vm - vd
            if du or dv:
                vm = vd + dv * abs(du) / math.hypot(du, dv)
    return ((gr - vd) / ppm * 100.0, (gr - vm) / ppm * 100.0)


def _select_view_masks(view, part=None, exclude=None):
    """Resolve (draw_mask, valid_mask_or_None) for a view given `part` and `exclude`."""
    fg = view["mask"]
    pmasks = view.get("masks", {})
    excl = []
    if exclude:
        excl.extend([exclude] if isinstance(exclude, str) else list(exclude))

    draw_mask = fg
    if part is not None:
        if isinstance(part, dict) and "exclude" in part:
            ex = part["exclude"]
            excl.extend([ex] if isinstance(ex, str) else list(ex))
        elif isinstance(part, (list, tuple)):
            for p in part:
                if isinstance(p, str) and p.startswith("-"):
                    excl.append(p[1:])
                elif p in pmasks:
                    draw_mask = pmasks[p]
                else:
                    raise ValueError(f"view {view['name']!r} has no mask for part {p!r}; available: {sorted(pmasks)}")
        elif isinstance(part, str) and part.startswith("-"):
            for item in part.split(","):
                item = item.strip()
                if item.startswith("-"):
                    excl.append(item[1:])
        elif isinstance(part, str):
            if part not in pmasks:
                raise ValueError(f"view {view['name']!r} has no mask for part {part!r}; available: {sorted(pmasks)}")
            draw_mask = pmasks[part]

    valid = None
    if excl:
        ex_mask = np.zeros_like(fg)
        for p in excl:
            if p not in pmasks:
                raise ValueError(f"view {view['name']!r} has no mask for part {p!r}; available: {sorted(pmasks)}")
            ex_mask |= pmasks[p]
        valid = ~ex_mask
    return draw_mask, valid


def _friendly_lm_name(name, uses_axis):
    if uses_axis and name in _BILATERAL_LABELS:
        return _BILATERAL_LABELS[name]
    return name


# ---- compare & overlay & write_gate ----------------------------------------
def compare(
    objs,
    sheet_obj,
    part=None,
    exclude=None,
    iou_min=0.85,
    outline_tol_cm=None,
    width_tol_cm=1.5,
    height_tol_cm=1.5,
    views=None,
):
    """Compare Blender mesh(es) against every view of `sheet_obj` from the exact same cameras.
    Returns {ok, summary, iou:{view:..}, findings:[..], loose_findings:[..], numbers}."""
    obj_list = _normalize_objs(objs)
    if not obj_list:
        raise ValueError("compare: no mesh objects given")
    v_order = list(views) if views is not None else sheet_obj.get("view_order", list(sheet_obj["views"].keys()))
    lms = sheet_obj.get("landmarks", {})

    iou_map = {}
    findings = []
    loose_findings = []
    view_nums = {}
    lm_nums = {k: {"loose": bool(v.get("loose", False)), "views": {}} for k, v in lms.items()}
    ok = True

    for vname in v_order:
        view = sheet_obj["views"][vname]
        cam = view["camera"]
        ppm = float(cam["px_per_m"])
        ax = float(cam["axis_px"])
        gr = float(cam["ground_px"])

        draw_mask, valid = _select_view_masks(view, part=part, exclude=exclude)
        mod_mask = silhouette(obj_list, cam)

        d_cmp = draw_mask if valid is None else (draw_mask & valid)
        m_cmp = mod_mask if valid is None else (mod_mask & valid)
        inter = int(np.count_nonzero(d_cmp & m_cmp))
        union = int(np.count_nonzero(d_cmp | m_cmp))
        iou = float(inter / union) if union > 0 else 1.0
        iou_map[vname] = iou

        d_edge = _outline(draw_mask, valid)
        m_edge = _outline(mod_mask, valid)
        m2d_px, m2d_pt = _max_directed_outline_dist(m_edge, d_edge)
        d2m_px, d2m_pt = _max_directed_outline_dist(d_edge, m_edge)

        def _px_to_cm_place(pt):
            if pt is None:
                return None
            return [round((pt[0] - ax) / ppm * 100.0, 2), round((gr - pt[1]) / ppm * 100.0, 2)]

        m2d_cm = float(m2d_px / ppm * 100.0) if m2d_px is not None else 0.0
        d2m_cm = float(d2m_px / ppm * 100.0) if d2m_px is not None else 0.0
        max_out_cm = max(m2d_cm, d2m_cm)
        view_nums[vname] = {
            "iou": round(iou, 6),
            "model_to_drawing_cm": round(m2d_cm, 3),
            "model_to_drawing_at_cm": _px_to_cm_place(m2d_pt),
            "model_to_drawing_px": [round(m2d_pt[0], 1), round(m2d_pt[1], 1)] if m2d_pt else None,
            "drawing_to_model_cm": round(d2m_cm, 3),
            "drawing_to_model_at_cm": _px_to_cm_place(d2m_pt),
            "drawing_to_model_px": [round(d2m_pt[0], 1), round(d2m_pt[1], 1)] if d2m_pt else None,
            "max_outline_cm": round(max_out_cm, 3),
        }

        if iou < iou_min:
            ok = False
            findings.append(f"{vname} IoU {iou:.3f} below {iou_min:.2f}")
        if outline_tol_cm is not None and max_out_cm > outline_tol_cm:
            ok = False
            if m2d_cm >= d2m_cm:
                at = view_nums[vname]["model_to_drawing_at_cm"]
                findings.append(f"outline {m2d_cm:.1f} cm outside drawing at s={at[0]:.1f} cm, z={at[1]:.1f} cm ({vname})")
            else:
                at = view_nums[vname]["drawing_to_model_at_cm"]
                findings.append(f"outline {d2m_cm:.1f} cm short of drawing at s={at[0]:.1f} cm, z={at[1]:.1f} cm ({vname})")

        # Per-landmark width and height checks in this view.
        for lname, entry in lms.items():
            if "point_m" not in entry:
                continue
            pt = entry["point_m"]
            loose = bool(entry.get("loose", False))
            w_res = _measure_landmark_width(draw_mask, mod_mask, valid, cam, lname, pt)
            h_res = _measure_landmark_height(draw_mask, mod_mask, valid, cam, lname, pt)
            rec = {}
            if w_res is not None:
                wd, wm, uses_axis = w_res
                dw = wm - wd
                rec["width_draw_cm"] = round(wd, 3)
                rec["width_model_cm"] = round(wm, 3)
                rec["width_diff_cm"] = round(dw, 3)
                if abs(dw) >= width_tol_cm:
                    label = _friendly_lm_name(lname, uses_axis)
                    adj = "too wide" if dw > 0 else "too narrow"
                    sent = f"{label} {abs(dw):.1f} cm {adj} ({vname})" if wm else f"{label} missing in the model ({vname})"
                    if loose:
                        loose_findings.append(sent + " [loose]")
                    else:
                        ok = False
                        findings.append(sent)
            if h_res is not None:
                hd, hm = h_res
                dh = hm - hd
                rec["height_draw_cm"] = round(hd, 3)
                rec["height_model_cm"] = round(hm, 3)
                rec["height_diff_cm"] = round(dh, 3)
                if abs(dh) >= height_tol_cm:
                    adj = "high" if dh > 0 else "low"
                    sent = f"{lname} {abs(dh):.1f} cm {adj} ({vname})"
                    if loose:
                        loose_findings.append(sent + " [loose]")
                    else:
                        ok = False
                        findings.append(sent)
            if rec:
                lm_nums[lname]["views"][vname] = rec

    min_iou = min(iou_map.values()) if iou_map else 0.0
    summary = (
        f"ok (min IoU {min_iou:.3f})"
        if ok
        else f"failed (min IoU {min_iou:.3f}, {len(findings)} findings): " + "; ".join(findings[:3])
    )
    return {
        "ok": ok,
        "summary": summary,
        "iou": iou_map,
        "findings": findings,
        "loose_findings": loose_findings,
        "numbers": {"views": view_nums, "landmarks": lm_nums},
    }


def _dilate(mask, radius=1):
    out = mask.copy()
    for _ in range(radius):
        g = out.copy()
        g[1:] |= out[:-1]
        g[:-1] |= out[1:]
        g[:, 1:] |= out[:, :-1]
        g[:, :-1] |= out[:, 1:]
        out = g
    return out


def overlay(objs, sheet_obj, view_name, path, part=None, exclude=None, result=None):
    """Render drawing and model outlines in one PNG with camera numbers and a 10 cm bar."""
    obj_list = _normalize_objs(objs)
    view = sheet_obj["views"][view_name]
    cam = view["camera"]
    ppm = float(cam["px_per_m"])
    ax = float(cam["axis_px"])
    gr = float(cam["ground_px"])
    h, w = view["image"].shape[:2]

    draw_mask, valid = _select_view_masks(view, part=part, exclude=exclude)
    mod_mask = silhouette(obj_list, cam)

    d_cmp = draw_mask if valid is None else (draw_mask & valid)
    m_cmp = mod_mask if valid is None else (mod_mask & valid)
    inter = int(np.count_nonzero(d_cmp & m_cmp))
    union = int(np.count_nonzero(d_cmp | m_cmp))
    iou = float(inter / union) if union > 0 else 1.0

    # Soften drawing slightly so colored outlines read sharply.
    canvas = (view["image"].astype(np.float32) * 0.78 + 255.0 * 0.22)
    if valid is not None:
        canvas[~valid] = canvas[~valid] * 0.55 + 160.0 * 0.45

    extra_m = m_cmp & ~d_cmp
    miss_d = d_cmp & ~m_cmp
    canvas[extra_m] = canvas[extra_m] * 0.78 + np.array([235.0, 50.0, 50.0]) * 0.22
    canvas[miss_d] = canvas[miss_d] * 0.78 + np.array([30.0, 140.0, 240.0]) * 0.22

    # Reference axis and ground lines.
    ax_c = int(round(ax))
    gr_r = int(round(gr))
    if 0 <= ax_c < w:
        canvas[:, ax_c] = canvas[:, ax_c] * 0.65 + np.array([120.0, 120.0, 120.0]) * 0.35
    if 0 <= gr_r < h:
        canvas[gr_r, :] = canvas[gr_r, :] * 0.65 + np.array([120.0, 120.0, 120.0]) * 0.35

    img = np.clip(np.rint(canvas), 0, 255).astype(np.uint8)

    d_edge = _dilate(_outline(draw_mask, valid), 1)
    m_edge = _dilate(_outline(mod_mask, valid), 1)
    both = d_edge & m_edge
    img[d_edge & ~both] = (0, 120, 245)     # drawing outline: blue
    img[m_edge & ~both] = (235, 40, 40)     # model outline: red
    img[both] = (25, 195, 70)               # matching outline: green

    # Landmark ticks (small yellow crosses).
    for entry in sheet_obj.get("landmarks", {}).values():
        if "point_m" not in entry:
            continue
        u, pv, _ = project_point(entry["point_m"], cam)
        ci, ri = int(round(u - 0.5)), int(round(pv - 0.5))
        if 3 <= ri < h - 3 and 3 <= ci < w - 3:
            col = (210, 180, 40) if entry.get("loose") else (255, 220, 0)
            img[ri, ci - 3:ci + 4] = col
            img[ri - 3:ri + 4, ci] = col

    # The camera's numbers and the overlap, for the band above the picture.
    scale = 2 if w >= 600 else 1
    c = cam["center"]
    max_cm = None
    if result and view_name in result.get("numbers", {}).get("views", {}):
        max_cm = result["numbers"]["views"][view_name]["max_outline_cm"]
    else:
        m2d, _ = _max_directed_outline_dist(_outline(mod_mask, valid), _outline(draw_mask, valid))
        d2m, _ = _max_directed_outline_dist(_outline(draw_mask, valid), _outline(mod_mask, valid))
        max_cm = max(m2d or 0.0, d2m or 0.0) / ppm * 100.0
    line1 = f"{view_name} YAW {cam['yaw_deg']:.0f} ORTHO {cam['ortho_scale']:.2f}M PPM {ppm:.0f} {w}X{h}"
    line2 = f"CTR {c[0]:.2f},{c[1]:.2f},{c[2]:.2f} IOU {iou:.3f} MAX {max_cm:.1f}CM"
    line3 = "DRAW=BLUE MODEL=RED MATCH=GREEN"
    lh = 9 * scale + 2
    # 10 cm scale bar at bottom-left.
    bar_px = max(4, int(round(0.10 * ppm)))
    bx0, by0 = 14, h - 18 - 7 * scale
    bx1 = min(w - 14, bx0 + bar_px)
    bg_x0, bg_y0 = max(0, bx0 - 6), max(0, by0 - 6)
    bg_x1, bg_y1 = min(w, max(bx1 + 6, bx0 + 6 * 5 * scale + 6)), min(h, h - 6)
    img[bg_y0:bg_y1, bg_x0:bg_x1] = (img[bg_y0:bg_y1, bg_x0:bg_x1] * 0.25 + 15).astype(np.uint8)
    bar_y = bg_y1 - 6
    img[max(0, bar_y - 1):min(h, bar_y + 2), bx0:bx1] = (255, 255, 255)
    img[max(0, bar_y - 4):min(h, bar_y + 4), bx0:min(w, bx0 + 2)] = (255, 255, 255)
    img[max(0, bar_y - 4):min(h, bar_y + 4), max(0, bx1 - 2):bx1] = (255, 255, 255)
    _ref_text(img, bx0, by0, "10 CM", (255, 255, 255), scale=scale)

    band = np.full((3 * lh + 12, w, 3), (20, 22, 26), np.uint8)  # above the picture, never over a head
    for k, (line, color) in enumerate(((line1, (255, 255, 255)), (line2, (235, 240, 245)), (line3, (210, 220, 230)))):
        _ref_text(band, 8, 8 + k * lh, line, color, scale=scale)
    img = np.concatenate([band, img])

    _write_png(path, img)
    return os.path.abspath(path)


def _to_jsonable(x):
    if isinstance(x, dict):
        return {str(k): _to_jsonable(v) for k, v in x.items()}
    if isinstance(x, (list, tuple)):
        return [_to_jsonable(v) for v in x]
    if isinstance(x, np.ndarray):
        return x.tolist()
    if isinstance(x, (np.bool_,)):
        return bool(x)
    if isinstance(x, (np.integer,)):
        return int(x)
    if isinstance(x, (np.floating,)):
        return float(x)
    return x


def write_gate(result, path, pictures=None, fingerprint=None):
    """Write a gate report in the shared schema: {ok, summary, fingerprint?, numbers, pictures}."""
    ok = bool(result.get("ok", False))
    summary = result.get("summary")
    if not summary:
        f = result.get("findings") or []
        summary = "ok" if ok else ("; ".join(f[:3]) if f else "failed")
    gate = {
        "ok": ok,
        "summary": str(summary),
        "numbers": _to_jsonable(result.get("numbers", {})),
        "pictures": [str(p) for p in (pictures if pictures is not None else result.get("pictures", []))],
    }
    fp = fingerprint if fingerprint is not None else result.get("fingerprint")
    if fp is not None:
        gate["fingerprint"] = str(fp)
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps(gate, indent=2, sort_keys=True) + "\n")
    return gate


# ---- CLI mode (`--check <sheet.json>`) -------------------------------------
if __name__ == "__main__":
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    if len(argv) >= 2 and argv[0] == "--check":
        s = model_sheet(argv[1], planes=False)
        res = sheet_check(s)
        print("TRINO_REF_CHECK " + json.dumps(_to_jsonable(res)))
        sys.exit(0 if res["ok"] else 1)
