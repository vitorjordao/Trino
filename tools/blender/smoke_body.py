# Smoke test of body_tools.py, the base body every character starts from.
#
#   blender --background --factory-startup --python tools/blender/smoke_body.py -- <out_dir>
#   (`cargo xtask blender smoke` runs it with the others)
#
# Gates, on every build and tier: `topo_check` finds nothing wrong, the two sides mirror
# each other, the triangles stay in the skill's table, the joints and the regions are all
# there; the same call twice gives the same vertices; and planted defects are heard.
import os

exec(open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "smoke_util.py"), encoding="utf-8").read())

TRIS = {"full": (5000, 7000), "low": (900, 1300)}
MUST = {"full": ("lips", "eyeball_l", "elbow_l", "knee_r", "shoulder_l", "wrist_r", "ankle_l"),
        "low": ("elbow_l", "knee_r", "shoulder_l", "wrist_r", "ankle_l")}

PLAN = {"loose_pieces": ["eyeball_l", "eyeball_r"], "min_joint_loops": 2}
# What `topo_check` says of the base body and we live with; anything else fails.
KNOWN = {
    # The root of the thumb: 6 edges on two vertices of each hand, on the side that folds.
    ("full", "poles_high_valence", "palm_l"),
    # The crotch: the legs' rings meet the trunk in 5-edge poles inside the hip's reach.
    ("full", "poles_forbidden", "leftUpperLeg"), ("low", "poles_forbidden", "leftUpperLeg"),
    # The 3DS's mitten toes bend on one ring.
    ("low", "joint_loops", "leftToes"), ("low", "joint_loops", "rightToes"),
}
# Not judged yet: `density` speaks of 1,200 edges of the full body and 240 of the low one.
# Whether its limit or the body is wrong is open (issue #392).
IGNORED = ("density",)


def tris(o):
    return sum(len(p.vertices) - 2 for p in o.data.polygons)


def points(o):
    return [tuple(v.co) for v in o.data.vertices]


def unmatched(pts, eps=2e-4):
    """How many points have no twin across X = 0."""
    grid = {}
    for p in pts:
        grid.setdefault(tuple(round(c / eps) for c in p), 1)
    near = [(i, j, k) for i in (-1, 0, 1) for j in (-1, 0, 1) for k in (-1, 0, 1)]
    out = 0
    for x, y, z in pts:
        a = tuple(round(c / eps) for c in (-x, y, z))
        out += not any((a[0] + i, a[1] + j, a[2] + k) in grid for i, j, k in near)
    return out


def main(out_dir, _render, report):
    ns = load_tools(out_dir, "topo_check.py", "body_tools.py")
    for tier, (lo, hi) in TRIS.items():
        found, sizes, sides, missing = {}, {}, {}, {}
        for build in ns["BUILDS"]:
            clear_scene()
            o = ns["body"](ns["proportions"](build), tier=tier)
            r = ns["topo_check"](o, plan=PLAN)
            found[build] = [(e["check"], e["region"], e["message"]) for e in r["errors"]
                            if (tier, e["check"], e["region"]) not in KNOWN and e["check"] not in IGNORED]
            sizes[build] = tris(o)
            sides[build] = unmatched(points(o))
            have = {k for k, n in ns["regions"](o.name).items() if n}
            missing[build] = [k for k in MUST[tier] if k not in have]
        report.gate(f"body_{tier}_topology", not any(found.values()), {k: v[:4] for k, v in found.items()})
        report.gate(f"body_{tier}_triangles", all(lo <= n <= hi for n in sizes.values()), sizes)
        report.gate(f"body_{tier}_mirrors", not any(sides.values()), sides)
        report.gate(f"body_{tier}_regions", not any(missing.values()), missing)

    clear_scene()
    t = ns["proportions"]("adult")
    parts = ns["body_parts"](t)
    total = sum(tris(o) for o in parts)
    report.gate("body_parts_for_the_n64", total <= 400 and all(o.get("trino_joint") for o in parts), {"parts": len(parts), "triangles": total})

    clear_scene()
    a = points(ns["body"](ns["proportions"]("child")))
    clear_scene()
    o = ns["body"](ns["proportions"]("child"))
    report.gate("body_is_repeatable", a == points(o), {"vertices": len(a)})

    # Planted: a hole at the elbow, and a vertex out of place on one side.
    bm = bmesh.new()
    bm.from_mesh(o.data)
    bm.faces.ensure_lookup_table()
    gone = ns["region_faces"](o.name, "elbow_l")[:3]
    bmesh.ops.delete(bm, geom=[bm.faces[i] for i in gone], context='FACES')
    bm.to_mesh(o.data)
    bm.free()
    heard = [e["message"] for e in ns["topo_check"](o, plan=PLAN)["errors"] if (e["check"], e["region"]) == ("open_borders", "elbow_l")]
    moved = points(o)
    moved[0] = (moved[0][0] + 0.02, *moved[0][1:])
    report.gate("body_defects_are_heard", bool(heard) and unmatched(moved) > 0, {"hole": heard})


smoke_main(main)
