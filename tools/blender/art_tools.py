# Art-plan helpers for Blender (issue #389): canonical part dumps so
# `cargo xtask art status|check|approve` can fingerprint parts and check
# budgets and border contracts deterministically.
#
# Load:
#   exec(open(r"<repo>/tools/blender/art_tools.py", encoding="utf-8").read(), bpy.app.driver_namespace)
#   ns["part_dump"]("Head", "target/art/lamplighter/parts/head.part.json")
#
# Or import directly when tools/blender is on sys.path:
#   import art_tools
#   art_tools.part_dump(bpy.data.objects["Cube"], "target/art/demo/parts/cube.part.json")

import bpy
import json
import os
from collections import defaultdict


def _r5(value):
    v = round(float(value), 5)
    return 0.0 if v == 0.0 else v


def _r4(value):
    v = round(float(value), 4)
    return 0.0 if v == 0.0 else v


def _resolve_object(obj):
    if isinstance(obj, str):
        found = bpy.data.objects.get(obj)
        if found is None:
            raise KeyError(f"Blender object `{obj}` not found")
        return found
    return obj


def _extract_region_attr(mesh):
    attr = mesh.attributes.get("region")
    if attr is None or attr.domain != 'FACE':
        return None
    dtype = attr.data_type
    out = []
    for item in attr.data:
        if dtype == 'STRING':
            val = item.value
            if isinstance(val, bytes):
                val = val.decode("utf-8", errors="replace")
            out.append(str(val))
        elif dtype in ('INT', 'INT8', 'INT32_2D'):
            out.append(int(item.value))
        elif dtype == 'BOOLEAN':
            out.append(bool(item.value))
        elif dtype == 'FLOAT':
            out.append(_r5(item.value))
        elif dtype in ('FLOAT_COLOR', 'BYTE_COLOR'):
            out.append([_r4(c) for c in item.color])
        else:
            out.append(str(getattr(item, "value", "")))
    return out


def _boundary_info(mesh, group_verts):
    """Find boundary edges (adjacent to exactly one polygon), group them into
    connected components (border loops), and match named vertex groups."""
    edge_face_counts = defaultdict(int)
    for poly in mesh.polygons:
        verts = poly.vertices
        n = len(verts)
        for i in range(n):
            a = verts[i]
            b = verts[(i + 1) % n]
            key = (a, b) if a < b else (b, a)
            edge_face_counts[key] += 1

    boundary_edges = [e for e, count in edge_face_counts.items() if count == 1]
    if not boundary_edges:
        return [], {}

    adj = defaultdict(list)
    for a, b in boundary_edges:
        adj[a].append((a, b))
        adj[b].append((a, b))

    visited_edges = set()
    loops = []  # list of (edge_count, frozenset_of_verts)
    for edge in boundary_edges:
        if edge in visited_edges:
            continue
        stack = [edge]
        visited_edges.add(edge)
        comp_edges = []
        comp_verts = set()
        while stack:
            cur = stack.pop()
            comp_edges.append(cur)
            comp_verts.add(cur[0])
            comp_verts.add(cur[1])
            for v in cur:
                for nxt in adj[v]:
                    if nxt not in visited_edges:
                        visited_edges.add(nxt)
                        stack.append(nxt)
        loops.append((len(comp_edges), frozenset(comp_verts)))

    border_loops = sorted(count for count, _ in loops)

    # Named borders:
    # 1. Vertex groups prefixed with `border:<name>` count boundary edges whose
    #    both endpoints are in the group.
    # 2. Any other vertex group whose exact vertex set equals a boundary loop
    #    registers that loop under the group's name.
    borders = {}
    for gname, vset in sorted(group_verts.items()):
        if gname.startswith("border:"):
            bname = gname[len("border:"):]
            if bname:
                count = sum(1 for a, b in boundary_edges if a in vset and b in vset)
                if count > 0:
                    borders[bname] = count
        else:
            for count, lverts in loops:
                if vset == lverts and gname not in borders:
                    borders[gname] = count
                    break

    return border_loops, borders


def part_dump(obj, path):
    """Write a canonical, sorted JSON dump of a mesh object for art-plan
    fingerprinting and Inspect gate checks.

    Records:
    - vertices (positions rounded to 1e-5 m)
    - faces (vertex index loops)
    - weights (sorted by vertex group name, rounded to 1e-4)
    - uvs (active UV layer per polygon loop, rounded to 1e-5)
    - regions (face `region` attribute, if present)
    - counts (vertices, faces, triangles, quads, ngons, border_loops, borders)
    """
    ob = _resolve_object(obj)
    if ob.type != 'MESH':
        raise TypeError(f"object `{ob.name}` is `{ob.type}`, expected MESH")

    bpy.context.view_layer.update()
    depsgraph = bpy.context.evaluated_depsgraph_get()
    eval_obj = ob.evaluated_get(depsgraph)
    mesh = eval_obj.to_mesh()
    try:
        vertices = [[_r5(v.co.x), _r5(v.co.y), _r5(v.co.z)] for v in mesh.vertices]
        faces = [list(p.vertices) for p in mesh.polygons]

        group_names = [g.name for g in ob.vertex_groups]
        group_verts = defaultdict(set)
        weights = []
        for vi, v in enumerate(mesh.vertices):
            vw = []
            for g in v.groups:
                if 0 <= g.group < len(group_names):
                    w = _r4(g.weight)
                    if w > 0.0:
                        gname = group_names[g.group]
                        vw.append([gname, w])
                        group_verts[gname].add(vi)
            vw.sort(key=lambda pair: pair[0])
            weights.append(vw)

        uv_layer = mesh.uv_layers.active
        if uv_layer is not None:
            uv_data = uv_layer.data
            uvs = [
                [[_r5(uv_data[li].uv.x), _r5(uv_data[li].uv.y)] for li in p.loop_indices]
                for p in mesh.polygons
            ]
        else:
            uvs = []

        regions = _extract_region_attr(mesh)

        triangles = sum(max(0, len(p.vertices) - 2) for p in mesh.polygons)
        quads = sum(1 for p in mesh.polygons if len(p.vertices) == 4)
        ngons = sum(1 for p in mesh.polygons if len(p.vertices) > 4)
        border_loops, borders = _boundary_info(mesh, group_verts)

        data = {
            "version": 1,
            "object": ob.name,
            "vertices": vertices,
            "faces": faces,
            "weights": weights,
            "uvs": uvs,
            "counts": {
                "vertices": len(vertices),
                "faces": len(faces),
                "triangles": triangles,
                "quads": quads,
                "ngons": ngons,
                "border_loops": border_loops,
                "borders": borders,
            },
        }
        if regions is not None:
            data["regions"] = regions
    finally:
        eval_obj.to_mesh_clear()

    out_path = os.path.abspath(path)
    os.makedirs(os.path.dirname(out_path), exist_ok=True)
    text = json.dumps(data, sort_keys=True, indent=2) + "\n"
    with open(out_path, "w", encoding="utf-8", newline="\n") as f:
        f.write(text)
    return data
