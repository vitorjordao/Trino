# Build the given head or body for hair/coat briefs using tools/blender/body_tools.py.
#
# Run headless via Blender:
#   blender --background --factory-startup --python tools/art-bench/prep_given.py -- \
#       --repo <work-dir> --kind head|body --build adult --tier full --out <work-dir>/given/head.blend
import argparse
import os
import sys

import bpy


def _parse_args(argv):
    if "--" in argv:
        argv = argv[argv.index("--") + 1:]
    else:
        argv = []
    p = argparse.ArgumentParser(description="Prepare given head/body blend from body_tools.py")
    p.add_argument("--repo", required=True, help="Clean repo copy containing tools/blender/body_tools.py")
    p.add_argument("--kind", required=True, choices=("head", "body"))
    p.add_argument("--build", default="adult", help="body_tools.proportions build name")
    p.add_argument("--tier", default="full", choices=("full", "low"))
    p.add_argument("--out", required=True, help="Output .blend path")
    return p.parse_args(argv)


def _clear_scene():
    bpy.ops.wm.read_factory_settings(use_empty=True)


def main():
    args = _parse_args(sys.argv)
    body_tools_path = os.path.join(args.repo, "tools", "blender", "body_tools.py")
    if not os.path.isfile(body_tools_path):
        raise FileNotFoundError(f"missing body_tools.py at {body_tools_path}")

    _clear_scene()
    ns = {"REPO": args.repo}
    with open(body_tools_path, "r", encoding="utf-8") as f:
        exec(compile(f.read(), body_tools_path, "exec"), ns)

    table = ns["proportions"](args.build)
    if args.kind == "head":
        obj = ns["part"]("head", table, tier=args.tier)
        obj.name = "given_head"
    else:
        obj = ns["body"](table, tier=args.tier, name="given_body")

    out_dir = os.path.dirname(os.path.abspath(args.out))
    os.makedirs(out_dir, exist_ok=True)
    bpy.ops.wm.save_as_mainfile(filepath=os.path.abspath(args.out))
    print(f"PREP_GIVEN ok kind={args.kind} object={obj.name} verts={len(obj.data.vertices)} out={args.out}")


if __name__ == "__main__":
    main()
