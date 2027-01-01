# QA renders for assets in Blender (driven by an AI agent through a Blender MCP
# server, or by hand from Blender's Python console).
#
# Load once per session — functions live in bpy.app.driver_namespace, which
# survives between MCP calls:
#   import bpy; exec(open(r"<repo>/tools/blender/qa_render.py", encoding="utf-8").read(),
#                    bpy.app.driver_namespace)
# Then: ns = bpy.app.driver_namespace; ns["turntable"]("turn.png", (0, 0, 1), 3.0)
#
#   shot(path, az, el, target, ortho, res=360, hide=(), annotate=False)
#       -> numpy image (orthographic camera; az 0 = from -Y; annotate adds az/el, scale & 10 cm bar)
#   sheet(path, tiles, cols, annotate=False, labels=None, title=None)
#       -> contact sheet PNG (open it with an image viewer / Read tool)
#   turntable(out, target, ortho, ..., annotate=False)
#       -> 8 azimuths + top/bottom views: the minimum before calling a mesh or its colors "done"
#   clip_sheet(obj, action, frames, views, out, ...) -> frames of an action, one row per view
#   orient_mode(True/False, name)        -> renderable "Face Orientation" (blue = front, red = back)
#   vertex_color_mode(True/False)        -> Workbench showing the vertex colors Trino will use
#   view_mode(name, obj=None)            -> 'wire', 'regions', 'depth', 'normals', 'silhouette', or None/'off'
#   closeup(part_name, ...)              -> frames a named object or face region tightly
#
# STATUS: validated on Blender 4.5 LTS and 5.2 LTS (headless, EEVEE/Workbench) by
# `cargo xtask blender smoke`. If Blender's API moves, fix this file and note it
# in .agents/skills/blender-asset/SKILL.md.
#
# Lessons that shaped this file:
# - Compose images inside Blender with numpy (bpy.data.images + pixels): some agent
#   machines have no Python/PIL outside Blender.
# - Workbench has no Face Orientation; the QA_Orient material uses
#   Geometry.Backfacing + Emission (needs no lights).
# - Empties and armatures are hidden from QA renders automatically.
# - `materials.clear()` sets every face's material index to 0: `view_mode` puts them back.
import bpy, json, math, os, tempfile
import numpy as np
import mathutils

SCRATCH = globals().get("SCRATCH") or tempfile.gettempdir()

# Tiny built-in 5x7 bitmap font (no PIL needed). Each glyph is 7 rows of 5 bits.
_FONT_5X7 = {
    " ": (0, 0, 0, 0, 0, 0, 0),
    "0": (0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E),
    "1": (0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E),
    "2": (0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F),
    "3": (0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E),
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
    "-": (0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00),
    "+": (0x00, 0x04, 0x04, 0x1F, 0x04, 0x04, 0x00),
    ":": (0x00, 0x0C, 0x0C, 0x00, 0x0C, 0x0C, 0x00),
    "/": (0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10),
    "%": (0x19, 0x1A, 0x02, 0x04, 0x08, 0x0B, 0x13),
    "_": (0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1F),
    "(": (0x02, 0x04, 0x08, 0x08, 0x08, 0x04, 0x02),
    ")": (0x08, 0x04, 0x02, 0x02, 0x02, 0x04, 0x08),
    "=": (0x00, 0x00, 0x1F, 0x00, 0x1F, 0x00, 0x00),
}

# Distinct high-contrast palette for `view_mode('regions')` (index 0 = unassigned neutral).
_REGION_PALETTE = [
    (0.74, 0.75, 0.78),
    (0.92, 0.30, 0.28),
    (0.22, 0.62, 0.94),
    (0.25, 0.80, 0.42),
    (0.96, 0.72, 0.16),
    (0.72, 0.34, 0.92),
    (0.18, 0.80, 0.78),
    (0.94, 0.40, 0.72),
    (0.66, 0.84, 0.22),
    (0.96, 0.50, 0.20),
    (0.42, 0.46, 0.96),
    (0.84, 0.78, 0.42),
]

_VIEW_STATE = {}


def _region_color(rid):
    """0 is the unassigned gray; the names past the palette start it again."""
    return _REGION_PALETTE[0 if rid <= 0 else 1 + (rid - 1) % (len(_REGION_PALETTE) - 1)]


def _draw_text(img, x, y, text, scale=1, fg=(1.0, 1.0, 1.0), bg=(0.06, 0.07, 0.09), bg_alpha=0.78):
    """Stamp crisp 5x7 text onto an (H, W, 3) float32 RGB image (top-left origin)."""
    h, w, _ = img.shape
    s = text.upper()
    if not s:
        return
    cw = 6 * scale
    ch = 7 * scale
    pad = max(2, 2 * scale)
    tw = len(s) * cw - scale
    bx0, by0 = max(0, x - pad), max(0, y - pad)
    bx1, by1 = min(w, x + tw + pad), min(h, y + ch + pad)
    if bg is not None and bx1 > bx0 and by1 > by0:
        bg_arr = np.asarray(bg, dtype=np.float32)
        img[by0:by1, bx0:bx1] = img[by0:by1, bx0:bx1] * (1.0 - bg_alpha) + bg_arr * bg_alpha
    fg_arr = np.asarray(fg, dtype=np.float32)
    cx = x
    for ch_char in s:
        glyph = _FONT_5X7.get(ch_char, _FONT_5X7[" "])
        for row_i, bits in enumerate(glyph):
            py0 = y + row_i * scale
            if py0 >= h or py0 + scale <= 0:
                continue
            for col_i in range(5):
                if bits & (1 << (4 - col_i)):
                    px0 = cx + col_i * scale
                    if px0 >= w or px0 + scale <= 0:
                        continue
                    img[max(0, py0):min(h, py0 + scale), max(0, px0):min(w, px0 + scale)] = fg_arr
        cx += cw


def _annotate_shot(img, az, el, ortho):
    """Overlay camera az/el, view width in cm, and a 10 cm scale bar onto `img`."""
    h, w, _ = img.shape
    scale = 2 if min(h, w) >= 340 else 1
    margin = 4 * scale
    _draw_text(img, margin, margin, f"AZ {az:.0f} EL {el:.0f}", scale=scale)
    ortho_cm = ortho * 100.0
    scale_lbl = f"{ortho_cm:.1f} CM WIDE" if ortho_cm < 10.0 else f"{ortho_cm:.0f} CM WIDE"
    lbl_w = (len(scale_lbl) * 6 - 1) * scale
    _draw_text(img, max(margin, w - lbl_w - margin), margin, scale_lbl, scale=scale)

    # What the colors of a mode mean: the depth they span, or each region's name in its color.
    y = margin + 12 * scale
    if _VIEW_STATE.get("mode") == "depth" and "depth_cm" in _VIEW_STATE:
        _draw_text(img, margin, y, f"DEPTH {_VIEW_STATE['depth_cm']:.0f} CM", scale=scale)
    elif _VIEW_STATE.get("mode") == "regions":
        for rid, name in _VIEW_STATE.get("regions", ())[:12]:
            _draw_text(img, margin, y, name, scale=scale, fg=_region_color(rid))
            y += 10 * scale

    # 10 cm bar (falls back to 1/5 or 50/100 cm only when 10 cm cannot fit legibly).
    bar_cm = 10.0
    bar_px = int(round((bar_cm / 100.0) / max(ortho, 1e-6) * w))
    if bar_px < 6:
        for cand in (50.0, 100.0, 500.0):
            px = int(round((cand / 100.0) / max(ortho, 1e-6) * w))
            if px >= 6:
                bar_cm, bar_px = cand, px
                break
    elif bar_px > int(w * 0.65):
        for cand in (5.0, 2.0, 1.0):
            px = int(round((cand / 100.0) / max(ortho, 1e-6) * w))
            if px <= int(w * 0.65):
                bar_cm, bar_px = cand, px
                break
    bar_px = max(4, min(bar_px, w - 2 * margin))
    bar_lbl = f"{bar_cm:.0f} CM"
    bar_h = max(2, 2 * scale)
    tick_h = max(4, 3 * scale)
    text_h = 7 * scale
    box_w = max(bar_px, (len(bar_lbl) * 6 - 1) * scale)
    x0 = margin
    y_bar = h - margin - tick_h
    y_txt = y_bar - text_h - 2 * scale
    pad = max(2, 2 * scale)
    bx0, by0 = max(0, x0 - pad), max(0, y_txt - pad)
    bx1, by1 = min(w, x0 + box_w + pad), min(h, y_bar + tick_h + pad)
    bg_arr = np.array([0.06, 0.07, 0.09], dtype=np.float32)
    img[by0:by1, bx0:bx1] = img[by0:by1, bx0:bx1] * 0.22 + bg_arr * 0.78
    _draw_text(img, x0, y_txt, bar_lbl, scale=scale, bg=None)
    img[y_bar:min(h, y_bar + bar_h), x0:min(w, x0 + bar_px)] = 1.0
    img[max(0, y_bar - (tick_h - bar_h)):min(h, y_bar + bar_h), x0:min(w, x0 + scale)] = 1.0
    ex = min(w - scale, x0 + bar_px - scale)
    img[max(0, y_bar - (tick_h - bar_h)):min(h, y_bar + bar_h), max(0, ex):min(w, ex + scale)] = 1.0
    return img


def _save_rgb_png(path, rgb):
    h, w, _ = rgb.shape
    img = bpy.data.images.new("_qa_tmp_save", w, h)
    try:
        rgba = np.concatenate([rgb[::-1].clip(0.0, 1.0), np.ones((h, w, 1), np.float32)], axis=2)
        img.pixels.foreach_set(rgba.ravel())
        img.filepath_raw = path
        img.file_format = 'PNG'
        img.save()
    finally:
        bpy.data.images.remove(img)


def _eevee_engine():
    sc = bpy.context.scene
    cur = sc.render.engine
    for e in ("BLENDER_EEVEE_NEXT", "BLENDER_EEVEE"):
        try:
            sc.render.engine = e
            sc.render.engine = cur
            return e
        except TypeError:
            pass
    return cur


def _cam():
    sc = bpy.context.scene
    cam = bpy.data.objects.get("QA_Cam")
    if cam is None:
        cam = bpy.data.objects.new("QA_Cam", bpy.data.cameras.new("QA_Cam"))
        sc.collection.objects.link(cam)
    cam.data.type = 'ORTHO'
    cam.data.clip_end = 500
    sc.camera = cam
    return cam


def _update_depth_range(cam_loc, view_dir):
    mat = bpy.data.materials.get("QA_Depth")
    if mat is None or not mat.use_nodes:
        return
    mr = mat.node_tree.nodes.get("DepthRange")
    if mr is None:
        return
    z_min, z_max = float("inf"), float("-inf")
    depsgraph = bpy.context.evaluated_depsgraph_get()
    for o in bpy.context.scene.objects:
        if o.type != 'MESH' or o.hide_render:
            continue
        eo = o.evaluated_get(depsgraph)
        for corner in eo.bound_box:
            wp = eo.matrix_world @ mathutils.Vector(corner)
            z = (wp - cam_loc).dot(view_dir)
            if z < z_min:
                z_min = z
            if z > z_max:
                z_max = z
    if not math.isfinite(z_min) or z_max <= z_min + 1e-4:
        z_min, z_max = 58.0, 62.0
    pad = max(0.02, (z_max - z_min) * 0.05)
    _VIEW_STATE["depth_cm"] = (z_max - z_min + 2.0 * pad) * 100.0  # white (near) to dark (far)
    mr.inputs["From Min"].default_value = z_min - pad
    mr.inputs["From Max"].default_value = z_max + pad


def shot(path, az, el, target, ortho, res=360, hide=(), annotate=False):
    """Orthographic render. az in degrees around Z (0 = from -Y, 90 = from +X,
    180 = from +Y), el = elevation in degrees. Blender is Z-up; Trino's glTF
    export converts to Y-up, so 'front' here is whatever faces -Y in Blender."""
    sc = bpy.context.scene
    cam = _cam()
    cam.data.ortho_scale = ortho
    t = mathutils.Vector(target)
    d = mathutils.Vector((math.cos(math.radians(el)) * math.sin(math.radians(az)),
                          -math.cos(math.radians(el)) * math.cos(math.radians(az)),
                          math.sin(math.radians(el))))
    cam.location = t + d * 60
    cam.rotation_euler = (-d).to_track_quat('-Z', 'Y').to_euler()
    sc.render.resolution_x = sc.render.resolution_y = res
    sc.render.resolution_percentage = 100
    sc.render.filepath = path
    sc.render.image_settings.file_format = 'PNG'
    hidden = []
    for o in bpy.data.objects:
        if (o.type in ('EMPTY', 'ARMATURE', 'CAMERA', 'LIGHT') or o.name in hide) and not o.hide_render:
            if o.name == "QA_Cam":
                continue
            o.hide_render = True
            hidden.append(o)
    if _VIEW_STATE.get("mode") == "depth":
        _update_depth_range(cam.location, -d.normalized())
    bpy.ops.render.render(write_still=True)
    for o in hidden:
        o.hide_render = False
    img = bpy.data.images.load(path, check_existing=False)
    a = np.array(img.pixels[:], dtype=np.float32).reshape(res, res, 4)[::-1, :, :3]
    bpy.data.images.remove(img)
    if annotate:
        a = _annotate_shot(a.copy(), az, el, ortho)
        _save_rgb_png(path, a)
    return a


def sheet(path, tiles, cols, annotate=False, labels=None, title=None):
    h, w, _ = tiles[0].shape
    rows = (len(tiles) + cols - 1) // cols
    scale = 2 if w >= 320 else 1
    header_h = (7 * scale + 8 * scale) if title else 0
    out = np.full((header_h + rows * h, cols * w, 3), 0.2, np.float32)
    if title:
        out[:header_h, :] = np.array([0.08, 0.09, 0.11], np.float32)
        _draw_text(out, 4 * scale, 4 * scale, title, scale=scale, bg=None)
    for i, t in enumerate(tiles):
        r, c = divmod(i, cols)
        y0 = header_h + r * h
        x0 = c * w
        tile = t.copy() if (labels is not None or annotate) else t
        if labels is not None and i < len(labels) and labels[i]:
            lbl = str(labels[i])
            lbl_w = (len(lbl) * 6 - 1) * scale
            _draw_text(tile, max(4, w - lbl_w - 4 * scale), h - 11 * scale, lbl, scale=scale)
        elif annotate and labels is None and not title:
            _draw_text(tile, max(4, w - 16), h - 12, f"{i + 1:02d}", scale=1)
        out[y0:y0 + h, x0:x0 + w] = tile
    img = bpy.data.images.new("qa_sheet", cols * w, header_h + rows * h)
    img.pixels[:] = np.concatenate([out[::-1], np.ones((header_h + rows * h, cols * w, 1), np.float32)], 2).ravel()
    img.filepath_raw = path
    img.file_format = 'PNG'
    img.save()
    bpy.data.images.remove(img)
    return path


def set_action(obj, action):
    """Assign an action (Blender 4.4+/5.x actions have slots)."""
    obj.animation_data_create()
    obj.animation_data.action = action
    if action is not None and getattr(action, "slots", None):
        obj.animation_data.action_slot = action.slots[0]


def clip_sheet(obj, action, frames, views, out, target=(0, 0, 1), ortho=3.0, res=220, annotate=False):
    """Frames of a clip. Rigid-part clips are one action per object named
    `<clip>__<object>` (rig_tools.make_clip): every object with such an
    action plays it, so the whole character moves, not just `obj`."""
    set_action(obj, action)
    clip = action.name.split("__")[0] if "__" in action.name else None
    playing = [obj]
    if clip:
        for o in bpy.data.objects:
            a = bpy.data.actions.get(f"{clip}__{o.name}")
            if a is not None and o is not obj:
                set_action(o, a)
                playing.append(o)
    tiles = []
    for az, el in views:
        for f in frames:
            bpy.context.scene.frame_set(int(f), subframe=float(f) - int(f))
            tiles.append(shot(os.path.join(SCRATCH, "_qa_tile.png"), az, el, target, ortho,
                              res=res, annotate=annotate))
    for o in playing:
        o.animation_data.action = None
    return sheet(os.path.join(SCRATCH, out), tiles, len(frames))


def vertex_color_mode(on=True):
    """Workbench showing the color attribute — what Trino bakes when the mesh
    has COLOR_0 (see color_tools.py for the priority rules)."""
    sc = bpy.context.scene
    sc.render.engine = 'BLENDER_WORKBENCH'
    sc.display.shading.light = 'STUDIO'
    sc.display.shading.color_type = 'VERTEX' if on else 'MATERIAL'


def _orient_material():
    m = bpy.data.materials.get("QA_Orient")
    if m:
        return m
    m = bpy.data.materials.new("QA_Orient")
    m.use_nodes = True
    nt = m.node_tree
    nt.nodes.clear()
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    em = nt.nodes.new("ShaderNodeEmission")
    geo = nt.nodes.new("ShaderNodeNewGeometry")
    mix = nt.nodes.new("ShaderNodeMix")
    mix.data_type = 'RGBA'
    mix.inputs[6].default_value = (0.15, 0.3, 1, 1)  # A: front
    mix.inputs[7].default_value = (1, 0.05, 0.05, 1)  # B: back
    nt.links.new(geo.outputs["Backfacing"], mix.inputs[0])
    nt.links.new(mix.outputs[2], em.inputs[0])
    nt.links.new(em.outputs[0], out.inputs[0])
    m.use_backface_culling = False
    return m


_ORIENT = {}


def orient_mode(on, name):
    """Render every face blue (front) / red (back). Trino culls back faces, so any
    red seen from outside is a hole in the game."""
    sc = bpy.context.scene
    obj = bpy.data.objects[name]
    if on:
        _ORIENT[name] = list(obj.data.materials)
        _ORIENT["engine"] = sc.render.engine
        m = _orient_material()
        if not obj.data.materials:
            obj.data.materials.append(m)
        for i in range(len(obj.data.materials)):
            obj.data.materials[i] = m
        sc.render.engine = _eevee_engine()
    elif name in _ORIENT:
        mats = _ORIENT.pop(name)
        obj.data.materials.clear()
        for m in mats:
            obj.data.materials.append(m)
        sc.render.engine = _ORIENT.get("engine", sc.render.engine)


def _make_emission_mat(name, rgba):
    m = bpy.data.materials.get(name) or bpy.data.materials.new(name)
    m.use_nodes = True
    nt = m.node_tree
    nt.nodes.clear()
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    em = nt.nodes.new("ShaderNodeEmission")
    em.inputs["Color"].default_value = rgba
    nt.links.new(em.outputs[0], out.inputs[0])
    return m


def _make_shaded_solid_mat(name, attr_name=None):
    """Headlight-lit Emission material (needs no scene lights, Standard-safe)."""
    m = bpy.data.materials.get(name) or bpy.data.materials.new(name)
    m.use_nodes = True
    nt = m.node_tree
    nt.nodes.clear()
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    em = nt.nodes.new("ShaderNodeEmission")
    geo = nt.nodes.new("ShaderNodeNewGeometry")
    dot = nt.nodes.new("ShaderNodeVectorMath")
    dot.operation = 'DOT_PRODUCT'
    dot.inputs[1].default_value = (0.42, -0.64, 0.64)
    mr = nt.nodes.new("ShaderNodeMapRange")
    mr.clamp = True
    mr.inputs["From Min"].default_value = -0.3
    mr.inputs["From Max"].default_value = 1.0
    mr.inputs["To Min"].default_value = 0.42
    mr.inputs["To Max"].default_value = 1.0
    nt.links.new(geo.outputs["Normal"], dot.inputs[0])
    nt.links.new(dot.outputs["Value"], mr.inputs["Value"])
    if attr_name:
        attr = nt.nodes.new("ShaderNodeAttribute")
        attr.attribute_name = attr_name
        mul = nt.nodes.new("ShaderNodeVectorMath")
        mul.operation = 'SCALE'
        nt.links.new(attr.outputs["Color"], mul.inputs[0])
        nt.links.new(mr.outputs["Result"], mul.inputs["Scale"])
        nt.links.new(mul.outputs["Vector"], em.inputs["Color"])
    else:
        comb = nt.nodes.new("ShaderNodeCombineColor")
        mul = nt.nodes.new("ShaderNodeMath")
        mul.operation = 'MULTIPLY'
        mul.inputs[1].default_value = 0.85
        nt.links.new(mr.outputs["Result"], mul.inputs[0])
        for ch in ("Red", "Green", "Blue"):
            nt.links.new(mul.outputs[0], comb.inputs[ch])
        nt.links.new(comb.outputs[0], em.inputs["Color"])
    nt.links.new(em.outputs[0], out.inputs[0])
    return m


def _make_depth_mat():
    m = bpy.data.materials.get("QA_Depth") or bpy.data.materials.new("QA_Depth")
    m.use_nodes = True
    nt = m.node_tree
    nt.nodes.clear()
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    em = nt.nodes.new("ShaderNodeEmission")
    cam = nt.nodes.new("ShaderNodeCameraData")
    mr = nt.nodes.new("ShaderNodeMapRange")
    mr.name = "DepthRange"
    mr.clamp = True
    mr.inputs["From Min"].default_value = 58.0
    mr.inputs["From Max"].default_value = 62.0
    mr.inputs["To Min"].default_value = 1.0
    mr.inputs["To Max"].default_value = 0.12
    nt.links.new(cam.outputs["View Z Depth"], mr.inputs["Value"])
    nt.links.new(mr.outputs["Result"], em.inputs["Color"])
    nt.links.new(em.outputs[0], out.inputs[0])
    return m


def _make_normals_mat():
    m = bpy.data.materials.get("QA_Normals") or bpy.data.materials.new("QA_Normals")
    m.use_nodes = True
    nt = m.node_tree
    nt.nodes.clear()
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    em = nt.nodes.new("ShaderNodeEmission")
    geo = nt.nodes.new("ShaderNodeNewGeometry")
    sc = nt.nodes.new("ShaderNodeVectorMath")
    sc.operation = 'SCALE'
    sc.inputs["Scale"].default_value = 0.5
    add = nt.nodes.new("ShaderNodeVectorMath")
    add.operation = 'ADD'
    add.inputs[1].default_value = (0.5, 0.5, 0.5)
    nt.links.new(geo.outputs["Normal"], sc.inputs[0])
    nt.links.new(sc.outputs["Vector"], add.inputs[0])
    nt.links.new(add.outputs["Vector"], em.inputs["Color"])
    nt.links.new(em.outputs[0], out.inputs[0])
    return m


def _make_attr_mat(attr_name, name="QA_Attr"):
    """A color attribute shown as it is (unlit)."""
    m = _make_emission_mat(name, (1.0, 1.0, 1.0, 1.0))
    nt = m.node_tree
    attr = nt.nodes.new("ShaderNodeAttribute")
    attr.attribute_name = attr_name
    em = next(n for n in nt.nodes if n.type == 'EMISSION')
    nt.links.new(attr.outputs["Color"], em.inputs["Color"])
    return m


def _make_checker_mat():
    """An 8x8 checker on the UV map (one cell of the first row is marked, to show which way
    up and mirrored), times the `_qa_tint` color attribute."""
    img = bpy.data.images.get("QA_CheckerImage")
    if img is None:
        n = 256
        img = bpy.data.images.new("QA_CheckerImage", n, n)
        y, x = np.mgrid[0:n, 0:n]
        cell = ((x // 32) + (y // 32)) % 2
        rgb = np.where(cell[..., None] == 1, np.array([0.80, 0.80, 0.82]), np.array([0.34, 0.36, 0.40]))
        rgb = rgb.astype(np.float32)
        rgb[(y < 32) & (x < 32)] = (0.9, 0.35, 0.2)
        rgb[(y < 32) & (x >= 32) & (x < 64)] = (0.25, 0.6, 0.9)
        img.pixels.foreach_set(np.concatenate([rgb, np.ones((n, n, 1), np.float32)], axis=2).ravel())
        img.pack()
    m = _make_emission_mat("QA_Checker", (1.0, 1.0, 1.0, 1.0))
    nt = m.node_tree
    em = next(n for n in nt.nodes if n.type == 'EMISSION')
    tex = nt.nodes.new("ShaderNodeTexImage")
    tex.image = img
    tex.interpolation = 'Closest'
    tint = nt.nodes.new("ShaderNodeAttribute")
    tint.attribute_name = "_qa_tint"
    mul = nt.nodes.new("ShaderNodeVectorMath")
    mul.operation = 'MULTIPLY'
    nt.links.new(tex.outputs["Color"], mul.inputs[0])
    nt.links.new(tint.outputs["Color"], mul.inputs[1])
    nt.links.new(mul.outputs["Vector"], em.inputs["Color"])
    return m


def _set_world_bg(rgba):
    sc = bpy.context.scene
    w = bpy.data.worlds.get("QA_World") or bpy.data.worlds.new("QA_World")
    w.use_nodes = True
    nt = w.node_tree
    nt.nodes.clear()
    out = nt.nodes.new("ShaderNodeOutputWorld")
    bg = nt.nodes.new("ShaderNodeBackground")
    bg.inputs["Color"].default_value = rgba
    bg.inputs["Strength"].default_value = 1.0
    nt.links.new(bg.outputs[0], out.inputs[0])
    sc.world = w
    return w


def _target_meshes(obj):
    if obj is None:
        return [o for o in bpy.context.scene.objects if o.type == 'MESH']
    if isinstance(obj, str):
        obj = bpy.data.objects[obj]
    if isinstance(obj, (list, tuple)):
        out = []
        for x in obj:
            o = bpy.data.objects[x] if isinstance(x, str) else x
            if o.type == 'MESH':
                out.append(o)
        return out
    out = []

    def walk(o):
        if o.type == 'MESH':
            out.append(o)
        for c in o.children:
            walk(c)

    walk(obj)
    return out


def _paint_region_preview_attr(o):
    me = o.data
    old = me.color_attributes.get("_QA_Regions")
    if old is not None:
        me.color_attributes.remove(old)
    attr = me.color_attributes.new("_QA_Regions", type='BYTE_COLOR', domain='CORNER')
    reg_attr = me.attributes.get("region")
    n_polys = len(me.polygons)
    if reg_attr is not None and reg_attr.domain == 'FACE' and reg_attr.data_type == 'INT':
        reg_ids = [0] * n_polys
        reg_attr.data.foreach_get("value", reg_ids)
    else:
        reg_ids = [0] * n_polys
    per_loop = np.zeros((len(me.loops), 4), dtype=np.float32)
    for p in me.polygons:
        rid = int(reg_ids[p.index])
        col = _region_color(rid)
        for li in p.loop_indices:
            per_loop[li, :3] = col
            per_loop[li, 3] = 1.0
    attr.data.foreach_set("color", per_loop.ravel())
    me.update()
    return attr.name


def _restore_view_mode():
    if not _VIEW_STATE:
        return
    sc = bpy.context.scene
    for name, mats in _VIEW_STATE.get("mats", {}).items():
        o = bpy.data.objects.get(name)
        if o is None or o.type != 'MESH':
            continue
        o.data.materials.clear()
        for m in mats:
            o.data.materials.append(m)
        idx = _VIEW_STATE["mat_index"][name]
        attr = o.data.attributes.get("material_index")
        if idx is not None:
            o.data.polygons.foreach_set("material_index", idx)
        elif attr is not None:
            o.data.attributes.remove(attr)
        mod = o.modifiers.get("_QA_Wire")
        if mod is not None:
            o.modifiers.remove(mod)
        attr = o.data.color_attributes.get("_QA_Regions")
        if attr is not None:
            o.data.color_attributes.remove(attr)
        o.data.update()
    if "engine" in _VIEW_STATE:
        sc.render.engine = _VIEW_STATE["engine"]
    if "view_transform" in _VIEW_STATE:
        sc.view_settings.view_transform = _VIEW_STATE["view_transform"]
    if "world" in _VIEW_STATE:
        sc.world = _VIEW_STATE["world"]
    for mname in _VIEW_STATE.get("temp_mats", ()):
        m = bpy.data.materials.get(mname)
        if m is not None and m.users == 0:
            bpy.data.materials.remove(m)
    w = bpy.data.worlds.get("QA_World")
    if w is not None and w.users == 0:
        bpy.data.worlds.remove(w)
    _VIEW_STATE.clear()


def view_mode(name, obj=None):
    """Switch headless render diagnostic mode:
    'wire' (quad wireframe over solid), 'regions' (face `region` attribute colors
    over wireframe), 'depth' (linear depth), 'normals' (world normals),
    'silhouette' (black on white), 'checker' (the active UV map, times the `_qa_tint`
    color attribute), 'paint:<name>' (that color attribute, unlit), or None/'off' to restore
    the scene cleanly."""
    if name is None or str(name).lower() in ("off", "none", "default", "solid"):
        _restore_view_mode()
        return {"mode": None}
    mode = str(name).lower()
    if mode not in ("wire", "regions", "depth", "normals", "silhouette", "checker") and not mode.startswith("paint:"):
        raise ValueError(f"unknown view_mode: {name}")
    _restore_view_mode()
    sc = bpy.context.scene
    targets = _target_meshes(obj)
    _VIEW_STATE["mode"] = mode
    _VIEW_STATE["engine"] = sc.render.engine
    _VIEW_STATE["view_transform"] = sc.view_settings.view_transform
    _VIEW_STATE["world"] = sc.world
    _VIEW_STATE["mats"] = {o.name: list(o.data.materials) for o in targets}
    _VIEW_STATE["mat_index"] = {}
    for o in targets:
        idx = None  # a mesh whose faces are all 0 may hold no index at all
        if o.data.attributes.get("material_index") is not None:
            idx = [0] * len(o.data.polygons)
            o.data.polygons.foreach_get("material_index", idx)
        _VIEW_STATE["mat_index"][o.name] = idx
    _VIEW_STATE["temp_mats"] = []

    sc.render.engine = _eevee_engine()
    # A depth or a normal is a number: 'Raw' writes it to the picture as it is.
    sc.view_settings.view_transform = 'Raw' if mode in ("depth", "normals") else 'Standard'

    if mode == "wire":
        _set_world_bg((0.16, 0.17, 0.19, 1.0))
        m_solid = _make_shaded_solid_mat("QA_WireSolid")
        m_edge = _make_emission_mat("QA_WireEdge", (0.04, 0.05, 0.07, 1.0))
        _VIEW_STATE["temp_mats"] = ["QA_WireSolid", "QA_WireEdge"]
        for o in targets:
            o.data.materials.clear()
            o.data.materials.append(m_solid)
            o.data.materials.append(m_edge)
            dims = max(o.dimensions.x, o.dimensions.y, o.dimensions.z, 0.05)
            mod = o.modifiers.new("_QA_Wire", 'WIREFRAME')
            mod.use_replace = False
            mod.use_even_offset = True
            mod.use_boundary = True
            mod.material_offset = 1
            mod.thickness = max(0.0008, dims * 0.004)
    elif mode == "regions":
        _set_world_bg((0.16, 0.17, 0.19, 1.0))
        m_reg = _make_shaded_solid_mat("QA_Regions", attr_name="_QA_Regions")
        m_edge = _make_emission_mat("QA_WireEdge", (0.04, 0.05, 0.07, 1.0))
        _VIEW_STATE["temp_mats"] = ["QA_Regions", "QA_WireEdge"]
        named = {}
        for o in targets:
            names = json.loads(o.get("trino_regions") or "[]")
            used = {d.value for d in o.data.attributes["region"].data} if "region" in o.data.attributes else ()
            named.update({n: i for i, n in enumerate(names) if i in used and i > 0})
            _paint_region_preview_attr(o)
            o.data.materials.clear()
            o.data.materials.append(m_reg)
            o.data.materials.append(m_edge)
            dims = max(o.dimensions.x, o.dimensions.y, o.dimensions.z, 0.05)
            mod = o.modifiers.new("_QA_Wire", 'WIREFRAME')
            mod.use_replace = False
            mod.use_even_offset = True
            mod.use_boundary = True
            mod.material_offset = 1
            mod.thickness = max(0.0006, dims * 0.003)
        _VIEW_STATE["regions"] = sorted((i, n) for n, i in named.items())
    elif mode == "depth":
        _set_world_bg((0.0, 0.0, 0.0, 1.0))
        m_depth = _make_depth_mat()
        _VIEW_STATE["temp_mats"] = ["QA_Depth"]
        for o in targets:
            o.data.materials.clear()
            o.data.materials.append(m_depth)
    elif mode == "normals":
        _set_world_bg((0.12, 0.12, 0.14, 1.0))
        m_nrm = _make_normals_mat()
        _VIEW_STATE["temp_mats"] = ["QA_Normals"]
        for o in targets:
            o.data.materials.clear()
            o.data.materials.append(m_nrm)
    elif mode == "checker" or mode.startswith("paint:"):
        _set_world_bg((0.16, 0.17, 0.19, 1.0))
        m_qa = _make_checker_mat() if mode == "checker" else _make_attr_mat(mode[len("paint:"):])
        _VIEW_STATE["temp_mats"] = [m_qa.name]
        for o in targets:
            o.data.materials.clear()
            o.data.materials.append(m_qa)
    elif mode == "silhouette":
        _set_world_bg((1.0, 1.0, 1.0, 1.0))
        m_sil = _make_emission_mat("QA_Silhouette", (0.0, 0.0, 0.0, 1.0))
        _VIEW_STATE["temp_mats"] = ["QA_Silhouette"]
        for o in targets:
            o.data.materials.clear()
            o.data.materials.append(m_sil)
    return {"mode": mode, "objects": [o.name for o in targets]}


def _region_world_pts(o, region_name):
    raw = o.get("trino_regions")
    if not raw:
        return None
    names = json.loads(raw) if isinstance(raw, str) else list(raw)
    if region_name not in names:
        return None
    rid = names.index(region_name)
    depsgraph = bpy.context.evaluated_depsgraph_get()
    eo = o.evaluated_get(depsgraph)
    me = eo.to_mesh()
    try:
        attr = me.attributes.get("region")
        if attr is None or attr.domain != 'FACE' or attr.data_type != 'INT':
            return None
        vals = [0] * len(me.polygons)
        attr.data.foreach_get("value", vals)
        v_idx = set()
        for p in me.polygons:
            if int(vals[p.index]) == rid:
                v_idx.update(p.vertices)
        if not v_idx:
            return None
        mw = eo.matrix_world
        return np.array([tuple(mw @ me.vertices[i].co) for i in v_idx], dtype=np.float64)
    finally:
        eo.to_mesh_clear()


def closeup(part_name, out=None, az=25, el=15, pad=1.4, res=360, annotate=True, obj=None, hide=()):
    """Frame a named object OR named face region tightly and render it."""
    pts = None
    target_obj = bpy.data.objects.get(part_name)
    if target_obj is not None and target_obj.type == 'MESH':
        depsgraph = bpy.context.evaluated_depsgraph_get()
        eo = target_obj.evaluated_get(depsgraph)
        me = eo.to_mesh()
        try:
            if len(me.vertices):
                mw = eo.matrix_world
                pts = np.array([tuple(mw @ v.co) for v in me.vertices], dtype=np.float64)
        finally:
            eo.to_mesh_clear()
    if pts is None:
        search = _target_meshes(obj)
        for o in search:
            rpts = _region_world_pts(o, part_name)
            if rpts is not None:
                pts = rpts
                break
    if pts is None or len(pts) == 0:
        raise KeyError(f"object or region not found for closeup: {part_name}")
    lo = pts.min(axis=0)
    hi = pts.max(axis=0)
    center = 0.5 * (lo + hi)
    d = mathutils.Vector((math.cos(math.radians(el)) * math.sin(math.radians(az)),
                          -math.cos(math.radians(el)) * math.cos(math.radians(az)),
                          math.sin(math.radians(el)))).normalized()
    q = (-d).to_track_quat('-Z', 'Y')
    right = np.array(q @ mathutils.Vector((1, 0, 0)), dtype=np.float64)
    up = np.array(q @ mathutils.Vector((0, 1, 0)), dtype=np.float64)
    rel = pts - center[None, :]
    ext_u = float((rel @ right).max() - (rel @ right).min())
    ext_v = float((rel @ up).max() - (rel @ up).min())
    ortho = max(ext_u, ext_v, 0.05) * float(pad)
    if out is None:
        out_path = os.path.join(SCRATCH, f"closeup_{part_name}.png")
    elif os.path.isabs(out):
        out_path = out
    else:
        out_path = os.path.join(SCRATCH, out)
    shot(out_path, az, el, tuple(center.tolist()), ortho, res=res, hide=hide, annotate=annotate)
    return out_path


def turntable(out, target, ortho, els=(10, 60, -40), azs=(0, 45, 90, 135, 180, 225, 270, 315),
              res=260, annotate=False):
    """Full turn + top/bottom views."""
    tiles = [shot(os.path.join(SCRATCH, "_qa_tile.png"), az, els[0], target, ortho,
                  res=res, annotate=annotate) for az in azs]
    for el in els[1:]:
        tiles += [shot(os.path.join(SCRATCH, "_qa_tile.png"), az, el, target, ortho,
                       res=res, annotate=annotate) for az in (30, 210)]
    return sheet(os.path.join(SCRATCH, out), tiles, 4)


def part_sheet(path, obj, views=((0.0, 0.0), (35.0, 20.0)), res=320):
    """A part of a building, seen as the budget sees it: wireframe, checker (underground
    faces brown, the ground line in the front view), its masks (entry, dirt,
    occlusion, free; gray without them) and its black silhouette. One row per mode, one
    column per view (az, el). Returns the path."""
    root = bpy.data.objects[obj] if isinstance(obj, str) else obj
    meshes = _target_meshes(root)
    if not meshes:
        raise ValueError(f"{root.name}: nothing to show")
    bpy.context.view_layer.update()
    pts = [o.matrix_world @ mathutils.Vector(c) for o in meshes for c in o.bound_box]
    lo = [min(p[i] for p in pts) for i in range(3)]
    hi = [max(p[i] for p in pts) for i in range(3)]
    target = tuple((a + b) / 2.0 for a, b in zip(lo, hi))
    ortho = 1.18 * max(math.dist(lo, hi) * 0.75, hi[2] - lo[2], 0.2)
    # Only the part is in the pictures.
    others = [o for o in bpy.context.scene.objects
              if o.type not in ('CAMERA', 'LIGHT') and o not in meshes and not o.hide_render]
    for o in others:
        o.hide_render = True
    added = []
    for me in dict.fromkeys(o.data for o in meshes):  # instances share a mesh
        under = [False] * len(me.polygons)
        if "arch_under" in me.attributes:
            me.attributes["arch_under"].data.foreach_get("value", under)
        surf = None
        names = ("_ENTRY", "_DIRT", "_OCCL", "_WET")  # the masks `arch_tools.masks` writes
        if all(n in me.attributes for n in names):
            surf = np.empty((len(me.loops), 4), np.float32)
            for k, n in enumerate(names):
                column = np.empty(len(me.loops), np.float32)
                me.attributes[n].data.foreach_get("value", column)
                surf[:, k] = column
        layers = {name: np.ones((len(me.loops), 4), np.float32) for name in
                  ("_qa_tint", "_qa_m0", "_qa_m1", "_qa_m2", "_qa_m3")}
        for p in me.polygons:
            for li in p.loop_indices:
                if under[p.index]:
                    layers["_qa_tint"][li, :3] = (0.55, 0.36, 0.22)
                if surf is None:
                    for k in range(4):
                        layers[f"_qa_m{k}"][li, :3] = 0.5
                else:
                    layers["_qa_m0"][li, :3] = _region_color(int(round(surf[li, 0])) + 1)
                    for k in (1, 2, 3):
                        layers[f"_qa_m{k}"][li, :3] = surf[li, k]
        active = me.color_attributes.active_color.name if me.color_attributes.active_color else None
        render = me.color_attributes.render_color_index
        made = []
        for name, data in layers.items():
            a = me.color_attributes.new(name, 'FLOAT_COLOR', 'CORNER')
            a.data.foreach_set("color", data.ravel())
            made.append(a.name)
        added.append((me, made, active, render))

    def ground(tile, el):
        row = int(round(res * (0.5 + target[2] / ortho)))
        if abs(el) < 1.0 and 0 <= row < res:
            tile[row, ::3] = (0.95, 0.65, 0.2)
        return tile

    rows = [("WIRE", "wire"), ("CHECKER", "checker"), ("ENTRY", "paint:_qa_m0"), ("DIRT", "paint:_qa_m1"),
            ("OCCLUSION", "paint:_qa_m2"), ("FREE", "paint:_qa_m3"), ("SILHOUETTE", "silhouette")]
    tiles, labels = [], []
    tmp = os.path.join(SCRATCH, "_part_tile.png")
    try:
        for label, mode in rows:
            view_mode(mode, root)
            for az, el in views:
                tiles.append(ground(shot(tmp, az, el, target, ortho, res=res), el))
                labels.append(f"{label} {az:.0f}")
        sheet(path, tiles, len(views), labels=labels, title=root.name)
    finally:
        view_mode(None)
        for o in others:
            o.hide_render = False
        for me, names, active, render in added:
            for name in names:
                a = me.color_attributes.get(name)
                if a is not None:
                    me.color_attributes.remove(a)
            if active and active in me.color_attributes:
                me.color_attributes.active_color = me.color_attributes[active]
            if 0 <= render < len(me.color_attributes):
                me.color_attributes.render_color_index = render
        img = bpy.data.images.get("QA_CheckerImage")
        if img is not None and img.users == 0:
            bpy.data.images.remove(img)
        if os.path.exists(tmp):
            os.remove(tmp)
    return path
