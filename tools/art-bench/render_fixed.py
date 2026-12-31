# Headless Blender renderer for tools/art-bench/bench.py score.
#
# Renders every fixed camera in brief.json twice (solid and wireframe) using
# tools/blender/qa_render.py, composes contact sheets with neutral view labels
# (never arm or run names), and measures quad counts (plus topo_check when
# available) without modifying the input .blend or .glb.
import argparse
import json
import os
import sys

import bpy


def _parse_args(argv):
    if "--" in argv:
        argv = argv[argv.index("--") + 1:]
    else:
        argv = []
    p = argparse.ArgumentParser(description="Render fixed cameras for an art-bench run")
    p.add_argument("--repo", required=True, help="Repo root containing tools/blender/qa_render.py")
    p.add_argument("--brief", required=True, help="Path to brief.json")
    p.add_argument("--blend", default="", help="Path to out/model.blend (preferred if present)")
    p.add_argument("--glb", default="", help="Path to out/model.glb (fallback if no .blend)")
    p.add_argument("--out-dir", required=True, help="Output directory for pictures/")
    return p.parse_args(argv)


def _mesh_objects(exclude_names):
    return [
        o for o in bpy.context.scene.objects
        if o.type == "MESH" and o.name not in exclude_names and not o.hide_render
    ]


def _quad_stats(objs):
    quads = 0
    tris = 0
    ngons = 0
    for o in objs:
        for poly in o.data.polygons:
            n = len(poly.vertices)
            if n == 4:
                quads += 1
            elif n == 3:
                tris += 1
            else:
                ngons += 1
    total = quads + tris + ngons
    return {
        "objects": [o.name for o in objs],
        "quads": quads,
        "tris": tris,
        "ngons": ngons,
        "total_faces": total,
        "quad_ratio": round(quads / total, 4) if total > 0 else 0.0,
    }


def _run_topo_check(repo, objs, profile):
    tc_path = os.path.join(repo, "tools", "blender", "topo_check.py")
    if not os.path.isfile(tc_path):
        return {"status": "not available", "reason": "tools/blender/topo_check.py not present"}
    if not objs:
        return {"status": "not available", "reason": "no authored mesh objects in scene"}
    try:
        ns = {"REPO": repo}
        with open(tc_path, "r", encoding="utf-8") as f:
            exec(compile(f.read(), tc_path, "exec"), ns)
        tc_fn = ns["topo_check"]
        reports = []
        all_ok = True
        total_errors = 0
        total_warnings = 0
        for o in objs:
            rep = tc_fn(o, profile=profile)
            ok = bool(rep.get("ok", False))
            errs = rep.get("errors", [])
            warns = rep.get("warnings", [])
            all_ok = all_ok and ok
            total_errors += len(errs)
            total_warnings += len(warns)
            reports.append({
                "object": o.name,
                "ok": ok,
                "errors_count": len(errs),
                "warnings_count": len(warns),
                "numbers": rep.get("numbers", {}),
            })
        return {
            "status": "pass" if all_ok else "fail",
            "ok": all_ok,
            "profile": profile,
            "errors_count": total_errors,
            "warnings_count": total_warnings,
            "objects": reports,
        }
    except Exception as exc:
        return {"status": "error", "ok": False, "error": str(exc)}


def main():
    args = _parse_args(sys.argv)
    os.makedirs(args.out_dir, exist_ok=True)
    with open(args.brief, "r", encoding="utf-8") as f:
        brief = json.load(f)

    source = None
    if args.blend and os.path.isfile(args.blend):
        bpy.ops.wm.open_mainfile(filepath=os.path.abspath(args.blend))
        source = "blend"
    elif args.glb and os.path.isfile(args.glb):
        bpy.ops.wm.read_factory_settings(use_empty=True)
        bpy.ops.import_scene.gltf(filepath=os.path.abspath(args.glb))
        source = "glb"
    else:
        raise FileNotFoundError(f"neither blend ({args.blend}) nor glb ({args.glb}) exists")

    qa_path = os.path.join(args.repo, "tools", "blender", "qa_render.py")
    if not os.path.isfile(qa_path):
        raise FileNotFoundError(f"missing qa_render.py at {qa_path}")

    ns = {"REPO": args.repo, "SCRATCH": args.out_dir}
    with open(qa_path, "r", encoding="utf-8") as f:
        exec(compile(f.read(), qa_path, "exec"), ns)

    given = brief.get("given") or {}
    given_obj_name = given.get("object_name")
    exclude = {given_obj_name} if given_obj_name else set()
    authored = _mesh_objects(exclude)
    all_meshes = _mesh_objects(set())

    qstats = _quad_stats(authored if authored else all_meshes)
    topo_res = _run_topo_check(args.repo, authored if authored else all_meshes, brief.get("profile", "prop"))

    cameras = brief.get("cameras", [])
    labels = [c["name"].replace("_", " ").upper() for c in cameras]

    # Solid pass (Workbench with vertex colors if present, Standard view transform).
    has_vcol = any(len(o.data.color_attributes) > 0 for o in all_meshes)
    ns["vertex_color_mode"](has_vcol)
    try:
        bpy.context.scene.view_settings.view_transform = "Standard"
    except Exception:
        pass

    solid_tiles = []
    cam_records = []
    for c in cameras:
        cname = c["name"]
        solid_file = f"{cname}_solid.png"
        solid_path = os.path.join(args.out_dir, solid_file)
        tile = ns["shot"](
            solid_path,
            float(c["az"]),
            float(c["el"]),
            tuple(float(v) for v in c["target"]),
            float(c["ortho"]),
            res=int(c.get("res", 360)),
            annotate=False,
        )
        solid_tiles.append(tile)
        cam_records.append({"name": cname, "solid": solid_file, "wire": f"{cname}_wire.png"})

    cols = min(3, max(1, len(solid_tiles)))
    solid_sheet_path = os.path.join(args.out_dir, "sheet_solid.png")
    if solid_tiles:
        ns["sheet"](solid_sheet_path, solid_tiles, cols, annotate=False, labels=labels)

    # Wireframe pass via qa_render.view_mode("wire").
    ns["view_mode"]("wire")
    wire_tiles = []
    try:
        for c in cameras:
            cname = c["name"]
            wire_file = f"{cname}_wire.png"
            wire_path = os.path.join(args.out_dir, wire_file)
            tile = ns["shot"](
                wire_path,
                float(c["az"]),
                float(c["el"]),
                tuple(float(v) for v in c["target"]),
                float(c["ortho"]),
                res=int(c.get("res", 360)),
                annotate=False,
            )
            wire_tiles.append(tile)
    finally:
        ns["view_mode"]("off")

    wire_sheet_path = os.path.join(args.out_dir, "sheet_wire.png")
    if wire_tiles:
        ns["sheet"](wire_sheet_path, wire_tiles, cols, annotate=False, labels=labels)

    meta = {
        "status": "ok",
        "source": source,
        "solid_sheet": "sheet_solid.png" if solid_tiles else None,
        "wire_sheet": "sheet_wire.png" if wire_tiles else None,
        "cameras": cam_records,
        "quad_stats": qstats,
        "topo_check": topo_res,
    }
    meta_path = os.path.join(args.out_dir, "render_meta.json")
    with open(meta_path, "w", encoding="utf-8", newline="\n") as f:
        json.dump(meta, f, indent=2)
        f.write("\n")
    print(f"RENDER_FIXED ok source={source} cameras={len(cameras)} quad_ratio={qstats['quad_ratio']}")


if __name__ == "__main__":
    main()
