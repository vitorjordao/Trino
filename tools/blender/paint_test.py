# Character textures end to end in Blender (issue #401):
#
#   blender --background --factory-startup --python tools/blender/paint_test.py -- <out_dir> [--no-render]
#   (or: cargo test -p xtask --test blender_paint -- --ignored, which also bakes
#   and draws the exported assets in the engine to verify color space end to end)
#
# Gates:
#   1. unwrap_body: face stretch <= 1.5, every region density within 20 % of plan,
#      zero overlap, straight tube strips, mirror=True increases density;
#   2. roundtrip_4cam: known texture photographed by 4 ortho cameras and projected
#      back within 4/255 on seen texels, unseen area reported and alpha 0;
#      also verifies ref_tools.model_sheet interoperability;
#   3. planted_flipped_view: flipping a view in the sheet MUST fail the 4/255 gate;
#   4. planted_no_occlusion: a front shield hides the wall behind it when occlusion
#      is on, and bleeds red through when occlusion=False (planted defect);
#   5. fill_unseen_explicit: region palette fill and nearest fill leave 0 % unseen;
#   6. flatten_palette: shaded tones snap to exact palette colors (hard and soft);
#   7. paint_ops: fill, line, patch, gradient, shade (with and without loop), slot
#      (including mirrored halves), and repainting a deformed mesh;
#   8. atlas_multi_object: two objects packed into one texture with zero overlap;
#   9. to_vertex: linear vertex colors on same mesh and cross-mesh transfer
#      (body -> N64 body_parts and 3DS low tier), high-contrast detail listed in lost;
#  10. determinism: two independent runs produce byte-identical PNGs and UVs;
#  11. speed_1024: 1024x1024 full pipeline on body + lamplighter sheet < 60 s;
#  12. exports color-space fixtures (textured, vertex-colored, color-slot) for
#      the Rust engine bake + render round-trip test.
#
# Prints one JSON line `TRINO_BLENDER_PAINT {...}` and exits non-zero on failure.
import bpy, json, math, os, sys, time, traceback
import numpy as np

REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))


def _clear_scene():
    for o in list(bpy.data.objects):
        bpy.data.objects.remove(o, do_unlink=True)
    for m in list(bpy.data.meshes):
        bpy.data.meshes.remove(m)
    for img in list(bpy.data.images):
        bpy.data.images.remove(img)


def _make_box(name, lo, hi, regions_by_face=None, subdiv=(1, 1, 1)):
    """Axis-aligned box mesh in [lo, hi] with optional subdivisions and per-face regions."""
    x0, y0, z0 = lo
    x1, y1, z1 = hi
    nx, ny, nz = subdiv
    verts, faces, regs = [], [], []
    vid = {}

    def v_at(p):
        key = tuple(round(float(c), 6) for c in p)
        if key not in vid:
            vid[key] = len(verts)
            verts.append(key)
        return vid[key]

    def add_grid(origin, du, dv, nu, nv, reg_name):
        for iu in range(nu):
            for iv in range(nv):
                u0, u1 = iu / nu, (iu + 1) / nu
                v0, v1 = iv / nv, (iv + 1) / nv
                p00 = origin + du * u0 + dv * v0
                p10 = origin + du * u1 + dv * v0
                p11 = origin + du * u1 + dv * v1
                p01 = origin + du * u0 + dv * v1
                faces.append((v_at(p00), v_at(p10), v_at(p11), v_at(p01)))
                regs.append(reg_name)

    O = np.array([x0, y0, z0], float)
    dx = np.array([x1 - x0, 0.0, 0.0])
    dy = np.array([0.0, y1 - y0, 0.0])
    dz = np.array([0.0, 0.0, z1 - z0])
    r = regions_by_face or {}
    # Outward normals: front (-Y), back (+Y), left (+X), right (-X), top (+Z), bottom (-Z)
    add_grid(O, dx, dz, nx, nz, r.get("front", "front"))
    add_grid(O + dy + dx, -dx, dz, nx, nz, r.get("back", "back"))
    add_grid(O + dx, dy, dz, ny, nz, r.get("left", "left"))
    add_grid(O + dy, -dy, dz, ny, nz, r.get("right", "right"))
    add_grid(O + dz, dx, dy, nx, ny, r.get("top", "top"))
    add_grid(O + dy, dx, -dy, nx, ny, r.get("bottom", "bottom"))

    me = bpy.data.meshes.new(name)
    me.from_pydata(verts, [], faces)
    me.update()
    o = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(o)
    names = sorted(set(regs))
    idx_map = {n: i for i, n in enumerate(names)}
    att = me.attributes.new("region", 'INT', 'FACE')
    att.data.foreach_set("value", [idx_map[rn] for rn in regs])
    o["trino_regions"] = json.dumps(names)
    me.update()
    return o


def _photograph_sheet(ns, objs, tex, out_dir, prefix, views_spec, ppm=400, view_w_m=1.2, view_h_m=1.2, ground_m=0.1):
    """Exact orthographic 4-camera photograph of the textured object(s), matching
    sheet.json conventions so round-trip projection can be measured honestly."""
    M = ns["_PtMesh"](objs)
    uv = M.uvs()[M.tri_loops]
    rgba_tex = tex.rgba()  # (S, S, 4) sRGB uint8
    S = tex.size
    tex_rgb = rgba_tex[..., :3].astype(float)
    w, h = int(round(view_w_m * ppm)), int(round(view_h_m * ppm))
    ground_px = h - ground_m * ppm
    paper = np.array([244, 239, 228], np.uint8)
    panels = []
    view_meta = []
    for vi, (vname, az_deg) in enumerate(views_spec):
        az = math.radians(az_deg)
        right = np.array([math.cos(az), math.sin(az), 0.0])
        away = np.array([-math.sin(az), math.cos(az), 0.0])
        P = M.co[M.tri_verts]  # (T, 3, 3)
        scr = np.stack([w * 0.5 + (P @ right) * ppm, ground_px - P[..., 2] * ppm], -1)
        pix, tri, bary = ns["_pt_raster"](scr, w, h)
        # Keep front-facing triangles (normal facing camera)
        facing = -(M.tri_nrm[tri] @ away)
        keep = facing > 0.01
        pix, tri, bary = pix[keep], tri[keep], bary[keep]
        depth = (bary * (P[tri] @ away)).sum(1)
        # Sort back-to-front so nearest depth wins in last-write
        order = np.argsort(-depth, kind="stable")
        pix, tri, bary = pix[order], tri[order], bary[order]
        # Nearest pixel win via overwrite
        best_tri = np.full(w * h, -1, int)
        best_bary = np.zeros((w * h, 3), float)
        best_tri[pix] = tri
        best_bary[pix] = bary
        hit = np.nonzero(best_tri >= 0)[0]
        img = np.broadcast_to(paper, (h * w, 3)).copy()
        if len(hit):
            st = np.einsum("ij,ijk->ik", best_bary[hit], uv[best_tri[hit]])
            xy = np.stack([st[:, 0] * S, (1.0 - st[:, 1]) * S], 1) - 0.5
            lo = np.floor(xy).astype(int)
            f = xy - lo
            col = np.zeros((len(hit), 3), float)
            for dx, dy in ((0, 0), (1, 0), (0, 1), (1, 1)):
                x = np.clip(lo[:, 0] + dx, 0, S - 1)
                y = np.clip(lo[:, 1] + dy, 0, S - 1)
                wt = (f[:, 0] if dx else 1.0 - f[:, 0]) * (f[:, 1] if dy else 1.0 - f[:, 1])
                col += tex_rgb[y, x] * wt[:, None]
            img[hit] = np.clip(np.rint(col), 0, 255).astype(np.uint8)
        panels.append(img.reshape(h, w, 3))
        view_meta.append({
            "name": vname,
            "azimuth_deg": float(az_deg),
            "rect_px": [vi * w, 0, w, h],
            "axis_px": vi * w + w * 0.5,
            "ground_px": float(ground_px),
        })
    sheet_img = np.concatenate(panels, axis=1)
    img_name = f"{prefix}.png"
    json_path = os.path.join(out_dir, f"{prefix}.json")
    ns["_pt_write_png"](os.path.join(out_dir, img_name), sheet_img)
    meta = {"image": img_name, "px_per_m": ppm, "views": view_meta}
    with open(json_path, "w", encoding="utf-8", newline="\n") as f:
        json.dump(meta, f, indent=2)
    return json_path, sheet_img, meta


def main():
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    out_dir = os.path.abspath(argv[0]) if argv else os.path.join(REPO_ROOT, "target", "blender_paint")
    os.makedirs(out_dir, exist_ok=True)

    ns = {"__name__": "trino_tools", "SCRATCH": out_dir, "REPO": REPO_ROOT}
    for f in ("body_tools.py", "ref_tools.py", "paint_tools.py", "trino_export.py"):
        exec(open(os.path.join(REPO_ROOT, "tools", "blender", f), encoding="utf-8").read(), ns)
    _clear_scene()

    report = {"blender": bpy.app.version_string, "gates": {}}
    failures = []

    def gate(name, ok, detail):
        report["gates"][name] = {"ok": bool(ok), "detail": detail}
        if not ok:
            failures.append(name)

    # ---- 1. unwrap on body_tools.body ---------------------------------------
    marks = json.load(open(os.path.join(REPO_ROOT, "art", "lamplighter", "sheet.json"), encoding="utf-8"))["landmarks"]
    t = ns["proportions_from"](marks)
    body = ns["body"](t, tier="full", name="body")
    t0 = time.monotonic()
    uv_rep = ns["unwrap"](body, seams="parts", per_region={"face": 2.0}, size=1024)
    t_unwrap = time.monotonic() - t0
    face_stats = uv_rep["regions"]["face"]
    ratios = {k: v["density_ratio"] for k, v in uv_rep["regions"].items()}
    min_ratio, max_ratio = min(ratios.values()), max(ratios.values())
    gate(
        "unwrap_body",
        uv_rep["overlap_texels"] == 0
        and face_stats["stretch_worst"] <= 1.5
        and face_stats["stretch_mean"] <= 1.25
        and min_ratio >= 0.80
        and max_ratio <= 1.20
        and uv_rep["straight"] > 0
        and uv_rep["waste_pct"] < 60.0,
        {
            "density": uv_rep["density_px_per_m"],
            "face_stretch_worst": face_stats["stretch_worst"],
            "face_stretch_mean": face_stats["stretch_mean"],
            "face_density_ratio": face_stats["density_ratio"],
            "density_ratio_range": [min_ratio, max_ratio],
            "overlap": uv_rep["overlap_texels"],
            "straight": uv_rep["straight"],
            "waste_pct": uv_rep["waste_pct"],
            "sec": round(t_unwrap, 2),
        },
    )

    body_mir = ns["body"](t, tier="full", name="body_mir")
    mir_rep = ns["unwrap"](body_mir, seams="parts", per_region={"face": 2.0}, mirror=True, size=1024)
    gate(
        "unwrap_mirror",
        mir_rep["overlap_texels"] == 0
        and mir_rep["mirrored_faces"] > 0
        and mir_rep["density_px_per_m"] > uv_rep["density_px_per_m"],
        {
            "mirrored_faces": mir_rep["mirrored_faces"],
            "density_mirrored": mir_rep["density_px_per_m"],
            "density_unmirrored": uv_rep["density_px_per_m"],
            "overlap": mir_rep["overlap_texels"],
        },
    )

    # ---- 2. 1024x1024 speed + full pipeline on body + lamplighter sheet -----
    t_pipe0 = time.monotonic()
    body_tex, body_proj = ns["project"](body, os.path.join(REPO_ROOT, "art", "lamplighter", "sheet.json"), size=1024)
    palette = {
        "skin": (222, 168, 132), "hair": (158, 74, 44), "coat": (52, 82, 100),
        "gold": (222, 152, 62), "shirt": (232, 220, 192), "leather": (138, 88, 52),
        "trouser": (92, 74, 66), "boot": (58, 46, 44), "eye": (70, 112, 96),
        "white": (246, 242, 234), "ink": (38, 28, 34), "blush": (232, 150, 122),
        "brass": (226, 186, 88),
    }
    flat_rep = ns["flatten"](body_tex, palette)
    fill_rep = ns["fill_unseen"](body_tex, body, how="region", colors={
        "face": (222, 168, 132), "mouth*": (92, 34, 36), "lip*": (204, 138, 110),
        "foot*": (58, 46, 44), "heel*": (58, 46, 44), "ball*": (58, 46, 44), "toe*": (58, 46, 44),
        "*": (222, 168, 132),
    })
    paint_rep = ns["paint"](body_tex, body, [
        {"op": "line", "loop": "lips", "width": 0.006, "color": (204, 138, 110)},
        {"op": "shade", "loop": ("between", "jaw", "neck"), "width": 0.04, "strength": 0.30, "below": True},
    ])
    body_tex_path = os.path.join(out_dir, "body_1024.png")
    body_tex.save(body_tex_path)
    t_pipe = t_unwrap + (time.monotonic() - t_pipe0)
    gate(
        "speed_1024",
        t_pipe < 60.0 and body_proj["unseen_pct"] > 0.0 and fill_rep["unseen_pct"] == 0.0,
        {
            "total_sec": round(t_pipe, 2),
            "unseen_before_fill_pct": body_proj["unseen_pct"],
            "unseen_after_fill_pct": fill_rep["unseen_pct"],
            "flat_texels": flat_rep["texels"],
            "paint_ops": paint_rep,
        },
    )

    # ---- 3. Cross-mesh to_vertex (body -> N64 body_parts and 3DS low) -------
    low = ns["body"](t, tier="low", name="body_low")
    parts = ns["body_parts"](t)
    v_low = ns["to_vertex"](low, body_tex)
    v_n64 = ns["to_vertex"](parts, body_tex)
    # Check distinct region colors survive on the N64 parts
    part_means = {}
    for po in parts:
        me = po.data
        att = me.color_attributes["Col"]
        c = np.empty(len(me.loops) * 4, np.float32)
        att.data.foreach_get("color", c)
        part_means[po.name] = [round(float(x), 3) for x in c.reshape(-1, 4)[:, :3].mean(0)]
    gate(
        "to_vertex_cross_mesh",
        v_low["unpainted_corners"] == 0
        and v_n64["unpainted_corners"] == 0
        and v_low["triangles"] > 0
        and v_n64["triangles"] > 0
        and len(set(tuple(v) for v in part_means.values())) >= 3,
        {
            "low": {k: v_low[k] for k in ("triangles", "lost_count", "unpainted_corners", "mean_error_255")},
            "n64": {k: v_n64[k] for k in ("triangles", "lost_count", "unpainted_corners", "mean_error_255")},
            "n64_part_count": len(parts),
        },
    )

    # Remove body objects before synthetic tests so BVHs stay small and clean
    _clear_scene()

    # ---- 4. 4-camera round-trip within 4/255 + unseen share + ref_tools -----
    rt_box = _make_box(
        "rt_box",
        (-0.22, -0.18, 0.15),
        (0.22, 0.18, 0.75),
        regions_by_face={"front": "front", "back": "back", "left": "left", "right": "right", "top": "top", "bottom": "bottom"},
        subdiv=(2, 2, 2),
    )
    ns["unwrap"](rt_box, seams="regions", size=512, margin=6)
    gt_tex = ns["canvas"](rt_box, size=512)
    gt_colors = {
        "front": (200, 120, 80),
        "back": (64, 148, 136),
        "left": (176, 152, 68),
        "right": (118, 92, 168),
        "top": (90, 170, 90),
        "bottom": (40, 60, 110),
    }
    ns["paint"](gt_tex, rt_box, [
        {"op": "fill", "within": r, "color": c} for r, c in gt_colors.items()
    ] + [
        # Asymmetric stripe on the front face so a flipped view is caught loudly
        {"op": "patch", "within": "front", "at": (0.11, -0.18, 0.50), "radius": 0.08, "color": (240, 220, 60), "soft": 0.05},
    ])
    views4 = [("front", 0.0), ("side", 90.0), ("back", 180.0), ("three_quarter", 40.0)]
    rt_json, rt_sheet_img, rt_meta = _photograph_sheet(ns, rt_box, gt_tex, out_dir, "rt_sheet", views4, ppm=512)

    proj_tex, proj_rep = ns["project"](rt_box, rt_json, size=512)
    pix = proj_tex.main["pix"]
    seen_sel = proj_tex.seen[pix]
    gt_rgb = np.rint(gt_tex.rgb[pix[seen_sel]] * 255.0)
    got_rgb = np.rint(proj_tex.rgb[pix[seen_sel]] * 255.0)
    # Check interior seen texels (away from the sharp patch boundary, and overall flat faces)
    flat_seen = seen_sel & np.isin(proj_tex.region, ["back", "left", "right"])
    flat_err = float(np.abs(gt_tex.rgb[pix[flat_seen]] - proj_tex.rgb[pix[flat_seen]]).max() * 255.0)
    all_err_p99 = float(np.percentile(np.abs(gt_rgb - got_rgb).max(1), 99))
    rgba_proj = proj_tex.rgba()
    unseen_mask = proj_tex.unseen_mask
    alpha_zero = int((rgba_proj[..., 3] == 0).sum())
    # Also test passing a ref_tools.model_sheet dict directly
    ref_s = ns["model_sheet"](rt_json, planes=False)
    proj_ref_tex, proj_ref_rep = ns["project"](rt_box, ref_s, size=512)
    ref_diff = int(np.abs(proj_tex.rgba().astype(int) - proj_ref_tex.rgba().astype(int)).max())
    gate(
        "roundtrip_4cam",
        flat_err <= 4.0
        and all_err_p99 <= 4.0
        and proj_rep["unseen_pct"] > 10.0
        and int(unseen_mask.sum()) == alpha_zero
        and alpha_zero > 0
        and ref_diff == 0,
        {
            "flat_max_err_255": round(flat_err, 2),
            "seen_p99_err_255": round(all_err_p99, 2),
            "unseen_pct": proj_rep["unseen_pct"],
            "unseen_by_region": proj_rep["unseen_by_region"],
            "alpha_zero_texels": alpha_zero,
            "ref_tools_interop_diff": ref_diff,
        },
    )

    # ---- 5. Planted defect: flipped front view MUST fail 4/255 --------------
    bad_img = rt_sheet_img.copy()
    x0, y0, w, h = rt_meta["views"][0]["rect_px"]
    bad_img[y0:y0 + h, x0:x0 + w] = bad_img[y0:y0 + h, x0:x0 + w][:, ::-1]
    bad_png = "rt_sheet_flipped.png"
    ns["_pt_write_png"](os.path.join(out_dir, bad_png), bad_img)
    bad_json = os.path.join(out_dir, "rt_sheet_flipped.json")
    with open(bad_json, "w", encoding="utf-8", newline="\n") as f:
        json.dump({**rt_meta, "image": bad_png}, f, indent=2)
    flip_tex, _ = ns["project"](rt_box, bad_json, views=["front"], size=512)
    f_seen = flip_tex.seen[flip_tex.main["pix"]] & (flip_tex.region == "front")
    flip_err = float(np.abs(gt_tex.rgb[flip_tex.main["pix"][f_seen]] - flip_tex.rgb[flip_tex.main["pix"][f_seen]]).max() * 255.0)
    gate(
        "planted_flipped_view",
        flip_err > 30.0,
        {"flipped_front_max_err_255": round(flip_err, 2)},
    )

    # ---- 6. Planted defect: missing occlusion MUST fail ---------------------
    wall = _make_box("wall", (-0.30, 0.05, 0.20), (0.30, 0.10, 0.80), subdiv=(2, 1, 2))
    shield = _make_box("shield", (-0.12, -0.15, 0.35), (0.12, -0.10, 0.65), subdiv=(1, 1, 1))
    ns["atlas"]([wall, shield], size=512, margin=6)
    occ_gt = ns["canvas"]([wall, shield], size=512)
    ns["paint"](occ_gt, wall, [{"op": "fill", "within": "front", "color": (30, 80, 230)}])
    ns["paint"](occ_gt, shield, [{"op": "fill", "within": "front", "color": (230, 30, 30)}])
    occ_json, _, _ = _photograph_sheet(ns, [wall, shield], occ_gt, out_dir, "occ_sheet", [("front", 0.0)], ppm=512)

    occ_on, _ = ns["project"]([wall, shield], occ_json, views=["front"], size=512, occlusion=True)
    occ_off, _ = ns["project"]([wall, shield], occ_json, views=["front"], size=512, occlusion=False)
    # Check texels on the wall's front face strictly behind the shield
    wall_front = occ_on.texels_of(wall, "front")
    pos_w = occ_on.main["pos"][wall_front]
    behind = (np.abs(pos_w[:, 0]) < 0.08) & (pos_w[:, 2] > 0.39) & (pos_w[:, 2] < 0.61)
    behind_pix = occ_on.main["pix"][wall_front][behind]
    on_seen = int(occ_on.seen[behind_pix].sum())
    off_seen = int(occ_off.seen[behind_pix].sum())
    off_red = float(occ_off.rgb[behind_pix, 0].mean() * 255.0) if off_seen else 0.0
    gate(
        "planted_no_occlusion",
        len(behind_pix) > 20 and on_seen == 0 and off_seen > 20 and off_red > 180.0,
        {
            "behind_texels": int(len(behind_pix)),
            "seen_with_occlusion": on_seen,
            "seen_without_occlusion": off_seen,
            "bleed_red_without_occlusion": round(off_red, 1),
        },
    )

    # ---- 7. fill_unseen (region + nearest) & flatten (hard + soft) ----------
    # First without a color for the 100%-unseen "right" region: never invents a color.
    fill_partial = ns["fill_unseen"](proj_tex, rt_box, how="region", colors={"top": (90, 170, 90), "bottom": (40, 60, 110)})
    # Now provide the region palette color for "right" too: unseen drops to 0 %.
    fill_r = ns["fill_unseen"](proj_tex, rt_box, how="region", colors={"right": (118, 92, 168)})
    top_sel = proj_tex.texels_of(rt_box, "top")
    top_err = float(np.abs(proj_tex.rgb[proj_tex.main["pix"][top_sel]] * 255 - [90, 170, 90]).max())
    # Also test nearest on a fresh projection with partially unseen faces
    proj_tex2, _ = ns["project"](rt_box, rt_json, size=512)
    fill_n = ns["fill_unseen"](proj_tex2, rt_box, how="nearest")
    gate(
        "fill_unseen_explicit",
        "right" in fill_partial["unseen_by_region"]
        and fill_partial["unseen_pct"] > 10.0
        and fill_r["unseen_pct"] == 0.0
        and top_err < 1.0
        and fill_n["filled_pct"] > 0.0,
        {
            "partial_left_right_unseen_pct": fill_partial["unseen_pct"],
            "region_unseen_after": fill_r["unseen_pct"],
            "top_color_err_255": round(top_err, 2),
            "nearest_filled_pct": fill_n["filled_pct"],
            "nearest_left_unseen_pct": fill_n["unseen_pct"],
        },
    )

    shaded = ns["canvas"](rt_box, size=512)
    pal = {"terracotta": (200, 120, 80), "teal": (64, 148, 136)}
    # Paint 0.72x shaded terracotta on front and 0.85x shaded teal on back
    ns["paint"](shaded, rt_box, [
        {"op": "fill", "within": "front", "color": (144, 86, 58)},
        {"op": "fill", "within": "back", "color": (54, 126, 116)},
        {"op": "fill", "within": ["left", "right", "top", "bottom"], "color": (200, 120, 80)},
    ])
    shaded_soft = ns["canvas"](rt_box, size=512)
    shaded_soft.rgb[:] = shaded.rgb
    shaded_soft.seen[:] = shaded.seen
    ns["flatten"](shaded, pal, soft=0.0)
    f_front = shaded.texels_of(rt_box, "front")
    f_back = shaded.texels_of(rt_box, "back")
    hard_err = max(
        float(np.abs(shaded.rgb[shaded.main["pix"][f_front]] * 255 - [200, 120, 80]).max()),
        float(np.abs(shaded.rgb[shaded.main["pix"][f_back]] * 255 - [64, 148, 136]).max()),
    )
    ns["flatten"](shaded_soft, pal, soft=0.04)
    soft_before = float(np.linalg.norm(ns["_pt_oklab"](np.array([144, 86, 58]) / 255) - ns["_pt_oklab"](np.array([200, 120, 80]) / 255)))
    soft_after = float(np.linalg.norm(ns["_pt_oklab"](shaded_soft.rgb[shaded_soft.main["pix"][f_front]].mean(0)) - ns["_pt_oklab"](np.array([200, 120, 80]) / 255)))
    gate(
        "flatten_palette",
        hard_err < 1.0 and 0.005 < soft_after < soft_before,
        {"hard_max_err_255": round(hard_err, 2), "soft_dist_before": round(soft_before, 4), "soft_dist_after": round(soft_after, 4)},
    )

    # ---- 8. paint ops (incl. shade default loop, slot on mirror, repaint) ---
    mir_box = _make_box("mir_box", (-0.20, -0.15, 0.10), (0.20, 0.15, 0.50), subdiv=(2, 1, 2))
    m_rep = ns["unwrap"](mir_box, seams="regions", mirror=True, size=512)
    m_tex = ns["canvas"](mir_box, size=512, color=(120, 160, 200))
    ops = [
        {"op": "line", "loop": ("between", "front", "top"), "offset": 0.03, "width": 0.015, "within": "front", "color": (250, 210, 40)},
        {"op": "line", "loop": ("between", "front", "bottom"), "offset": 0.02, "width": 0.010, "dash": 0.03, "gap": 0.03, "within": "front", "color": (240, 220, 140)},
        {"op": "gradient", "within": "front", "axis": "z", "stops": [(0.10, (40, 60, 80)), (0.50, (180, 200, 220))]},
        {"op": "weave", "within": "front", "scale": 0.012, "strength": 0.08, "mottle": 0.04, "seed": 3},
        {"op": "grain", "within": "back", "scale": 0.02, "strength": 0.12, "octaves": 2, "seed": 5},
        {"op": "strands", "within": "left", "scale": 0.01, "stretch": 6.0, "strength": 0.15, "center": (0.0, 0.0, 0.30), "seed": 7},
        {"op": "shade", "within": "front", "width": 0.05, "strength": 0.35},
        {"op": "slot", "within": "front", "slot": 1},
    ]
    op_res = ns["paint"](m_tex, mir_box, ops)
    # Procedural ops must actually vary texel values deterministically.
    back_vals = m_tex.rgb[m_tex.main["pix"][m_tex.texels_of(mir_box, "back")]]
    left_vals = m_tex.rgb[m_tex.main["pix"][m_tex.texels_of(mir_box, "left")]]
    proc_std_ok = float(back_vals.std()) > 0.01 and float(left_vals.std()) > 0.01
    # Check EVERY front face (both left and mirrored right!) got _SLOT == 1
    att_s = mir_box.data.attributes["_SLOT"]
    sv = np.empty(len(mir_box.data.polygons), np.int32)
    att_s.data.foreach_get("value", sv)
    names_m = json.loads(mir_box["trino_regions"])
    r_att = mir_box.data.attributes["region"]
    rv = np.empty(len(mir_box.data.polygons), np.int32)
    r_att.data.foreach_get("value", rv)
    front_slots = [int(sv[i]) for i in range(len(rv)) if names_m[rv[i]] == "front"]
    other_slots = [int(sv[i]) for i in range(len(rv)) if names_m[rv[i]] != "front"]
    # Repaint after stretching mesh in Z: line follows the moved border!
    for v in mir_box.data.vertices:
        v.co.z *= 1.3
    mir_box.data.update()
    m_tex2 = ns["canvas"](mir_box, size=512, color=(120, 160, 200))
    ns["paint"](m_tex2, mir_box, [ops[0]])
    f_sel2 = m_tex2.texels_of(mir_box, "front")
    yellow = m_tex2.rgb[m_tex2.main["pix"][f_sel2], 0] > 0.85
    mean_z_line = float(m_tex2.main["pos"][f_sel2][yellow, 2].mean()) if yellow.any() else 0.0
    # Top moved from 0.50 to 0.65, offset 0.03 below -> line near z = 0.62
    gate(
        "paint_ops_and_reapply",
        m_rep["mirrored_faces"] > 0
        and len(front_slots) >= 4
        and all(s == 1 for s in front_slots)
        and all(s == 0 for s in other_slots)
        and abs(mean_z_line - 0.62) < 0.015
        and proc_std_ok
        and all(r["texels"] > 0 for r in op_res),
        {
            "front_slots": front_slots,
            "moved_line_z_m": round(mean_z_line, 4),
            "expected_z_m": 0.62,
            "back_grain_std": round(float(back_vals.std()), 4),
            "left_strands_std": round(float(left_vals.std()), 4),
            "ops": op_res,
        },
    )

    # ---- 9. atlas (two objects in one texture) ------------------------------
    a_rep = ns["atlas"]([wall, shield], size=512, margin=4)
    gate(
        "atlas_multi_object",
        a_rep["overlap_texels"] == 0 and a_rep["charts"] >= 12 and a_rep["waste_pct"] < 75.0,
        {"charts": a_rep["charts"], "overlap": a_rep["overlap_texels"], "waste_pct": a_rep["waste_pct"]},
    )

    # ---- 10. to_vertex lost-detail reporting --------------------------------
    coarse = _make_box("coarse", (-0.25, -0.25, 0.0), (0.25, 0.25, 0.50), subdiv=(1, 1, 1))
    ns["unwrap"](coarse, seams="regions", size=512, margin=6)
    c_tex = ns["canvas"](coarse, size=512, color=(60, 120, 180))
    # Paint a bold high-contrast patch in the middle of the front face (cannot be represented by 4 corner verts!)
    ns["paint"](c_tex, coarse, [
        {"op": "patch", "within": "front", "at": (0.0, -0.25, 0.25), "radius": 0.12, "color": (240, 230, 40), "soft": 0.02},
    ])
    v_rep = ns["to_vertex"](coarse, c_tex)
    lost_regions = {x["region"] for x in v_rep["lost"]}
    gate(
        "to_vertex_lost_detail",
        v_rep["lost_count"] >= 2 and "front" in lost_regions and "back" not in lost_regions,
        {"lost_count": v_rep["lost_count"], "lost_regions": sorted(lost_regions), "mean_error_255": v_rep["mean_error_255"]},
    )

    # ---- 11. Determinism (two runs, exact same PNG bytes and UVs) -----------
    def run_once(tag):
        b = _make_box(tag, (-0.22, -0.18, 0.15), (0.22, 0.18, 0.75), subdiv=(2, 2, 2))
        ns["unwrap"](b, seams="regions", size=512, margin=6)
        uv_arr = ns["_PtMesh"](b).uvs().copy()
        tx, _ = ns["project"](b, rt_json, size=512)
        ns["flatten"](tx, list(gt_colors.values()))
        ns["fill_unseen"](tx, b, how="region", colors={"top": (90, 170, 90), "bottom": (40, 60, 110)})
        ns["paint"](tx, b, [{"op": "shade", "within": "front", "width": 0.05, "strength": 0.2}])
        p = os.path.join(out_dir, f"det_{tag}.png")
        tx.save(p)
        return open(p, "rb").read(), uv_arr

    b1, uv1 = run_once("det_a")
    b2, uv2 = run_once("det_b")
    gate(
        "determinism",
        b1 == b2 and np.array_equal(uv1, uv2) and len(b1) > 100,
        {"png_bytes": len(b1), "bytes_equal": b1 == b2, "uvs_equal": bool(np.array_equal(uv1, uv2))},
    )

    # ---- 12. Color-space end-to-end export fixtures -------------------------
    # A clean centered unit box facing -Y (Blender front = Trino +Z with mirror_x=false/true),
    # painted with mid-tone sRGB colors where sRGB vs linear differs by ~60-80/255:
    #   front: terracotta (200, 120, 80)
    #   back:  teal       (64, 148, 136)
    _clear_scene()
    cs_tex_obj = _make_box("cs_textured", (-0.5, -0.5, 0.0), (0.5, 0.5, 1.0), subdiv=(1, 1, 1))
    ns["unwrap"](cs_tex_obj, seams="regions", size=256, margin=6)
    cs_gt = ns["canvas"](cs_tex_obj, size=256)
    cs_front_rgb = (200, 120, 80)
    cs_back_rgb = (64, 148, 136)
    cs_slot_rgb = (255, 255, 255)
    ns["paint"](cs_gt, cs_tex_obj, [
        {"op": "fill", "within": "front", "color": cs_front_rgb},
        {"op": "fill", "within": "back", "color": cs_back_rgb},
        {"op": "fill", "within": ["left", "right", "top", "bottom"], "color": (128, 128, 128)},
    ])
    cs_sheet_json, _, _ = _photograph_sheet(
        ns, cs_tex_obj, cs_gt, out_dir, "cs_sheet",
        [("front", 0.0), ("back", 180.0)],
        ppm=256, view_w_m=1.4, view_h_m=1.4, ground_m=0.2,
    )
    cs_proj, _ = ns["project"](cs_tex_obj, cs_sheet_json, size=256)
    ns["fill_unseen"](cs_proj, cs_tex_obj, how="region", colors={"left": (128, 128, 128), "right": (128, 128, 128), "top": (128, 128, 128), "bottom": (128, 128, 128)})
    cs_png_path = os.path.join(out_dir, "cs_tex.png")
    cs_proj.save(cs_png_path)
    # Export textured GLB (no materials, no COLOR_0 -> white vertex color * sRGB texture)
    ns["export_glb"](["cs_textured"], os.path.join(out_dir, "cs_textured.glb"), animations=False)

    # Same geometry converted down to linear vertex colors via to_vertex
    cs_vert_obj = _make_box("cs_vertex", (-0.5, -0.5, 0.0), (0.5, 0.5, 1.0), subdiv=(1, 1, 1))
    ns["to_vertex"](cs_vert_obj, cs_proj)
    ns["export_glb"](["cs_vertex"], os.path.join(out_dir, "cs_vertex.glb"), animations=False)

    # Color slot fixture: front marked as slot 1 (grayscale white texture + _SLOT=1),
    # exported both textured and vertex-colored (transferred via to_vertex)
    cs_slot_t = _make_box("cs_slot_t", (-0.5, -0.5, 0.0), (0.5, 0.5, 1.0), subdiv=(1, 1, 1))
    ns["unwrap"](cs_slot_t, seams="regions", size=256, margin=6)
    cs_slot_tex = ns["canvas"](cs_slot_t, size=256, color=cs_front_rgb)
    ns["paint"](cs_slot_tex, cs_slot_t, [{"op": "slot", "within": "front", "slot": 1, "base": cs_front_rgb}])
    cs_slot_tex.save(os.path.join(out_dir, "cs_slot.png"))
    ns["export_glb"](["cs_slot_t"], os.path.join(out_dir, "cs_slot_textured.glb"), animations=False)

    cs_slot_v = _make_box("cs_slot_v", (-0.5, -0.5, 0.0), (0.5, 0.5, 1.0), subdiv=(1, 1, 1))
    ns["to_vertex"](cs_slot_v, cs_slot_tex)
    ns["export_glb"](["cs_slot_v"], os.path.join(out_dir, "cs_slot_vertex.glb"), animations=False)

    with open(os.path.join(out_dir, "color_truth.json"), "w", encoding="utf-8", newline="\n") as f:
        json.dump({
            "front_srgb": list(cs_front_rgb),
            "back_srgb": list(cs_back_rgb),
            "slot_base_srgb": list(cs_slot_rgb),
        }, f, indent=2)
    gate("color_fixtures_exported", os.path.isfile(os.path.join(out_dir, "cs_textured.glb"))
         and os.path.isfile(os.path.join(out_dir, "cs_vertex.glb"))
         and os.path.isfile(os.path.join(out_dir, "cs_slot_vertex.glb")),
         {"out_dir": out_dir})

    report["ok"] = not failures
    report["failures"] = failures
    print("TRINO_BLENDER_PAINT " + json.dumps(report, sort_keys=True))
    sys.exit(0 if report["ok"] else 1)


if __name__ == "__main__":
    try:
        main()
    except Exception:
        traceback.print_exc()
        sys.exit(2)
