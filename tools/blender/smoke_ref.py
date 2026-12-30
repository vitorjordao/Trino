# Smoke test of ref_tools.py (issue #390): the sheet, the comparison and their own error.
#
#   blender --background --factory-startup --python tools/blender/smoke_ref.py -- <out_dir> [--no-render]
#   (or: cargo xtask blender smoke)
#
# The sheet is drawn from body_tools' body with the tool's own raster, so the
# right answers are known. No render engine and no display. Every gate also has
# a case that must fail. Prints one `TRINO_BLENDER_SMOKE {...}` line.
import bpy, hashlib, json, math, os, sys, time, traceback
import numpy as np

REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", ".."))
PPM = 400
W, H, GROUND = 600, 790, 760.0  # pixels of a view; the ground's row
VIEWS = (("front", 0.0), ("side", 90.0), ("back", 180.0), ("three_quarter", 40.0))
PAPER, SKIN, HAIR = (244, 239, 228), (222, 168, 132), (158, 74, 44)


def main():
    t0 = time.time()
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    out = os.path.join(os.path.abspath(argv[0]) if argv else os.path.join(REPO_ROOT, "target", "blender_smoke"), "ref")
    os.makedirs(out, exist_ok=True)
    ns = {"__name__": "trino_tools"}
    for f in ("body_tools.py", "ref_tools.py"):
        with open(os.path.join(REPO_ROOT, "tools", "blender", f), encoding="utf-8") as src:
            exec(src.read(), ns)
    for o in list(bpy.data.objects):
        bpy.data.objects.remove(o, do_unlink=True)

    report = {"blender": bpy.app.version_string, "gates": {}}
    failures = []

    def gate(name, ok, detail):
        report["gates"]["ref_" + name] = {"ok": bool(ok), "detail": detail}
        if not ok:
            failures.append("ref_" + name)

    def raises(kind, f):
        try:
            f()
        except kind:
            return True
        return False

    # ---- a sheet drawn from the body itself ------------------------------
    table = ns["proportions"]("adult")
    body = ns["body"](table)
    marks = {k: {"point_m": v, "loose": k == "mouth"} for k, v in table["landmarks"].items()
             if k in ("skull_top", "chin", "mouth", "shoulder_l", "elbow_l", "wrist_l", "hip_l", "knee_l", "ankle_l")}
    blank = np.zeros((H, W, 3), np.uint8)
    blank[:20, :20] = 255  # `elevation` wants a drawing; only the cameras are used here
    cams = {n: ns["elevation"](blank, yaw=yaw, px_per_m=PPM, axis_px=W / 2, ground_px=GROUND, name=n, planes=False)["camera"]
            for n, yaw in VIEWS}

    def drawn(name, obj=body):
        r = ns["raster"](obj, cams[name])
        img = np.full((H, W, 3), PAPER, np.uint8)
        img[r["mask"]] = SKIN
        img[:int(GROUND - 1.66 * PPM)][r["mask"][:int(GROUND - 1.66 * PPM)]] = HAIR
        return img

    pics = {n: drawn(n) for n, _ in VIEWS}

    def strip(pictures):
        return np.concatenate([pictures[n] for n, _ in VIEWS], 1)

    def described(image):
        return {"image": image, "height_m": 1.76, "px_per_m": PPM, "part_colors": {"skin": SKIN, "hair": HAIR},
                "views": [{"name": n, "azimuth_deg": yaw, "rect_px": [i * W, 0, W, H], "axis_px": i * W + W / 2,
                           "ground_px": GROUND} for i, (n, yaw) in enumerate(VIEWS)], "landmarks": marks}

    ns["_write_png"](os.path.join(out, "sheet.png"), strip(pics))
    with open(os.path.join(out, "sheet.json"), "w", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps(described("sheet.png"), indent=2) + "\n")
    sheet = ns["model_sheet"](os.path.join(out, "sheet.json"))

    # ---- the tool's own error: the model against its own sheet ------------
    own = ns["compare"](body, sheet)
    gate("own_sheet_iou", own["ok"] and min(own["iou"].values()) >= 0.99 and len(own["iou"]) == 4 and not own["findings"],
         {"iou": own["iou"], "findings": own["findings"]})

    # The raster against arithmetic: a 1 m box turned 45 degrees is sqrt(2) wide.
    me = bpy.data.meshes.new("box")
    me.from_pydata([(x, y, z) for x in (-0.5, 0.5) for y in (-0.5, 0.5) for z in (0, 1)], [],
                   [(0, 1, 3, 2), (4, 6, 7, 5), (0, 4, 5, 1), (2, 3, 7, 6), (0, 2, 6, 4), (1, 5, 7, 3)])
    at = me.attributes.new("tag", "INT", "FACE")
    at.data.foreach_set("value", [1, 2, 3, 4, 5, 6])
    box = bpy.data.objects.new("box", me)
    bpy.context.scene.collection.objects.link(box)
    box.rotation_euler = (0, 0, math.radians(45))
    bpy.context.view_layer.update()
    r = ns["raster"]([body, box], cams["front"], attributes=["tag"])
    only = ns["raster"](box, cams["front"], attributes=["tag"])
    area = np.count_nonzero(only["mask"]) / PPM**2
    near = float(only["depth"][only["mask"]].min())
    gate("raster", abs(area - math.sqrt(2)) < 0.005 and abs(near + math.sqrt(0.5)) < 0.005
         and set(np.unique(only["attributes"]["tag"])) == {0, 1, 3} and set(np.unique(r["object_id"])) == {0, 1, 2}
         and raises(KeyError, lambda: ns["raster"](box, cams["front"], attributes=["tga"])),
         {"area_m2": area, "nearest_m": near, "faces_seen": np.unique(only["attributes"]["tag"]).tolist()})
    bpy.data.objects.remove(box, do_unlink=True)

    # ---- shoulders 3 cm wider --------------------------------------------
    def changed(name, f):
        o = body.copy()
        o.data = body.data.copy()
        o.name = name
        bpy.context.scene.collection.objects.link(o)
        co = np.empty(len(o.data.vertices) * 3, np.float32)
        o.data.vertices.foreach_get("co", co)
        o.data.vertices.foreach_set("co", f(co.reshape(-1, 3)).ravel())
        o.data.update()
        return o

    def widen(p):
        p[:, 0] += np.sign(p[:, 0]) * 0.015 * np.clip((np.abs(p[:, 0]) - 0.06) / 0.08, 0, 1) * (p[:, 2] > 1.30)
        out_arm = (np.abs(p[:, 0]) > 0.20) & (p[:, 2] <= 1.30)
        p[out_arm, 0] += np.sign(p[out_arm, 0]) * 0.015
        return p

    wide = changed("wide", widen)
    res = ns["compare"](wide, sheet)
    got = res["numbers"]["landmarks"]["shoulder_l"]["views"]["front"]["width_diff_cm"]
    gate("shoulders_3cm", not res["ok"] and abs(got - 3.0) <= 0.3 and "shoulders 3.0 cm too wide (front)" in res["findings"]
         and all("shoulder" in f for f in res["findings"]), {"measured_cm": got, "findings": res["findings"]})

    # ---- a loose point is told and does not fail; a hard one does ---------
    def drop_chin(p):  # the lower face 2.4 cm down, in front of the neck
        m = (p[:, 2] > 1.47) & (p[:, 2] < 1.56) & (p[:, 1] < -0.045)
        p[m, 2] -= 0.024
        return p

    low = changed("low_chin", drop_chin)
    hard = ns["compare"](low, sheet, views=["side"])
    sheet["landmarks"]["chin"]["loose"] = True
    soft = ns["compare"](low, sheet, views=["side"])
    sheet["landmarks"]["chin"]["loose"] = False
    said = [f for f in hard["findings"] if f.startswith("chin") and f.endswith("low (side)")]
    gate("loose_landmark", said and not any(f.startswith("chin") for f in soft["findings"])
         and any(f.startswith("chin") for f in soft["loose_findings"]), {"hard": hard["findings"], "loose": soft["loose_findings"]})

    # ---- a missing arm, and comparing by part ------------------------------
    armless = changed("armless", lambda p: np.where((np.abs(p[:, :1]) > 0.30) & (p[:, 2:] > 0.8), [[0.0, 0.0, 1.2]], p))
    res = ns["compare"](armless, sheet, views=["front"])
    gate("missing_arm", "wrist_l missing in the model (front)" in res["findings"], res["findings"])

    # The drawing has hair that the bald body has not: left out by its color, the rest agrees.
    hair = changed("hair", lambda p: p * np.where(p[:, 2:] > 1.70, [[1.7, 1.7, 1.0]], 1.0))
    haired = ns["model_sheet"](described(strip({**pics, "front": drawn("front", hair)})), planes=False)
    bald = ns["compare"](body, haired, views=["front"], outline_tol_cm=1.0)
    skin = ns["compare"](body, haired, views=["front"], outline_tol_cm=1.0, exclude="hair")
    gate("parts", not bald["ok"] and skin["ok"] and raises(ValueError, lambda: ns["compare"](body, haired, exclude="hiar")),
         {"all": bald["findings"], "without_hair": skin["summary"]})

    # ---- sheet_check -------------------------------------------------------
    good = ns["sheet_check"](sheet)
    named = {}
    for scaled, _ in VIEWS:  # 5 % larger about the feet, each view in turn
        ys = np.floor(GROUND + (np.arange(H) + 0.5 - GROUND) / 1.05).astype(int)
        xs = np.floor(W / 2 + (np.arange(W) + 0.5 - W / 2) / 1.05).astype(int)
        big = pics[scaled][np.clip(ys, 0, H - 1)][:, np.clip(xs, 0, W - 1)]
        image = strip({**pics, scaled: big})
        bad = ns["model_sheet"]({**described(image), "part_colors": None}, planes=False)
        c = ns["sheet_check"](bad)
        named[scaled] = {"ok": c["ok"], "bad_views": c["bad_views"], "first": c["findings"][:1]}
        if scaled == "side":  # the same picture with no numbers beside it: each view takes its own scale
            plain = ns["model_sheet"](image, height_m=1.76, planes=False,
                                views=[{"name": n, "yaw": yaw, "rect": [i * W, 0, W, H]} for i, (n, yaw) in enumerate(VIEWS)])
            named["plain image, side"] = {"ok": ns["sheet_check"](plain)["ok"], "bad_views": ns["sheet_check"](plain)["bad_views"]}
            two = {**bad, "view_order": ["front", "side"]}
            pair = ns["sheet_check"](two)
            named["two views"] = {"ok": pair["ok"], "bad_views": pair["bad_views"][:2]}
    gate("sheet_check_names_the_view", good["ok"] and all(
        not v["ok"] and v["bad_views"] == {"plain image, side": ["side"], "two views": ["front", "side"]}.get(k, [k])
        and (k not in dict(VIEWS) or k in v["first"][0]) for k, v in named.items()), named)

    lamp = ns["model_sheet"](os.path.join(REPO_ROOT, "art", "lamplighter", "sheet.json"), planes=False)
    c = ns["sheet_check"](lamp)
    gate("lamplighter_sheet", c["ok"], c["summary"])

    # A body made from landmarks: the trunk goes with wider shoulders and hips.
    far = {k: list(v["point_m"]) for k, v in marks.items()}
    for k in ("shoulder_l", "elbow_l", "wrist_l"):
        far[k][0] += 0.034
    far["hip_l"][0] += 0.020
    plain, moved = (ns["proportions_from"](m)["torso"] for m in (marks, far))
    grown = [round(b[1] - a[1], 4) for a, b in zip(plain, moved)]
    quads = ns["quad_report"](ns["body"](ns["proportions_from"](far), name="far"))
    gate("body_from_landmarks", grown[0] >= 0.019 and max(grown[8:11]) > 0.030 and max(grown[3:6] + grown[13:]) == 0.0
         and quads["quads"] == quads["faces"] and quads["bad_edges"] == 0, grown)

    # ---- marks in the views -> a point ---------------------------------------
    want = table["landmarks"]["wrist_l"]
    at = {}
    for i, (n, _) in enumerate(VIEWS):
        u, v, _ = ns["project_point"](want, sheet["views"][n]["camera"])
        at[n] = [u + i * W, v]
    copy = os.path.join(out, "marked.json")
    side = {k: at[k] for k in ("front", "side")}
    ns["landmarks"](sheet, {"wrist_l": {"views": side}}, write=True, path=copy)
    with open(copy, encoding="utf-8") as f:
        kept = json.load(f)["landmarks"]["wrist_l"]
    three = ns["triangulate"](sheet, {k: at[k] for k in ("front", "side", "back")} | {"three_quarter": [at["three_quarter"][0], at["three_quarter"][1] - 16]})
    pair = ns["triangulate"](sheet, {"front": at["front"], "side": [at["side"][0], at["side"][1] - 16]})
    gate("landmarks", max(abs(a - b) for a, b in zip(kept["point_m"], want)) < 1e-4 and kept["views"] == side
         and not three["ok"] and three["message"].startswith("three_quarter") and not pair["ok"]
         and raises(ValueError, lambda: ns["triangulate"](sheet, {k: at[k] for k in ("front", "back")})),
         {"point_m": kept["point_m"], "three": three["message"], "two": pair["message"]})

    # ---- cameras and planes in Blender say the same ---------------------------
    from bpy_extras.object_utils import world_to_camera_view
    from mathutils import Vector
    scene, worst = bpy.context.scene, 0.0
    scene.render.resolution_x, scene.render.resolution_y = W, H
    bpy.context.view_layer.update()
    for n, _ in VIEWS:
        for p in table["landmarks"].values():
            u, v, _ = ns["project_point"](p, sheet["views"][n]["camera"])
            c = world_to_camera_view(scene, sheet["views"][n]["camera_obj"], Vector(p))
            worst = max(worst, abs(c.x * W - u), abs((1 - c.y) * H - v))
    ns["save_cameras"](sheet, os.path.join(out, "cameras.json"))
    same = json.dumps(ns["load_cameras"](os.path.join(out, "cameras.json"))) == json.dumps(sheet["cameras"])
    z = [(sheet["views"]["side"]["plane"].matrix_world @ v.co).z for v in sheet["views"]["side"]["plane"].data.vertices]
    gate("blender_cameras", worst < 0.01 and same and abs(min(z) + (H - GROUND) / PPM) < 1e-5,
         {"worst_px": worst, "round_trip": same, "plane_bottom_m": min(z)})

    # ---- a building's elevation with a person beside it (#371) -----------------
    house = np.full((500, 700, 4), 0, np.uint8)
    house[80:480, 200:600] = 255
    e = ns["elevation"](house, height_m=8.0, yaw=90.0, name="house", figure_m=1.8)
    fz = [v.co.z for v in e["figure"].data.vertices]
    gate("elevation", e["camera"]["px_per_m"] == 50.0 and e["camera"]["ground_px"] == 480.0 and e["camera"]["axis_px"] == 400.0
         and abs(min(fz)) < 1e-6 and abs(max(fz) - 1.8) < 1e-6, {"px_per_m": e["camera"]["px_per_m"], "figure_m": max(fz)})

    # ---- the picture, the gate file, and the same bytes twice --------------------
    digest = []
    for k in range(2):
        again = ns["compare"](wide, sheet, views=["front"])
        p = ns["overlay"](wide, sheet, "front", os.path.join(out, "overlay.png"), result=again)
        ns["write_gate"](again, os.path.join(out, "gate.json"), pictures=["overlay.png"])
        blob = b""
        for f in (p, os.path.join(out, "gate.json")):
            with open(f, "rb") as fh:
                blob += fh.read()
        digest.append(hashlib.sha256(blob).hexdigest())
    with open(os.path.join(out, "gate.json"), encoding="utf-8") as f:
        g = json.load(f)
    gate("deterministic", digest[0] == digest[1]
         and set(g) == {"ok", "summary", "numbers", "pictures"} and g["ok"] is False, digest[0][:16])

    report["seconds"] = round(time.time() - t0, 1)
    report["ok"] = not failures
    report["failed"] = failures
    print("TRINO_BLENDER_SMOKE " + json.dumps(report))
    return 0 if not failures else 1


try:
    code = main()
except Exception:
    traceback.print_exc()
    print("TRINO_BLENDER_SMOKE " + json.dumps({"ok": False, "error": traceback.format_exc()[-2000:]}))
    code = 2
sys.exit(code)
