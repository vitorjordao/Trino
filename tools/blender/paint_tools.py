# Character textures: UVs with a checked density, color projected from the
# model sheet, painted details, and the way down to vertex colors (issue #401).
#
# Load: exec(open(r"<repo>/tools/blender/paint_tools.py", encoding="utf-8").read(), ns)
#
#   r = ns["unwrap"](o, per_region={"face": 2.0}, size=1024)      # UVs + report
#   tex, seen = ns["project"](o, "art/x/sheet.json")              # colors from the sheet
#   ns["flatten"](tex, {"skin": (222, 168, 132), "coat": (52, 82, 100)})
#   ns["fill_unseen"](tex, o, how="region")                       # explicit, never implied
#   ns["paint"](tex, o, [{"op": "line", "loop": ("open", "coat"), "offset": 0.02,
#                         "width": 0.008, "color": (222, 152, 62)}])
#   tex.save("assets/shared/sprites/x.png")                       # sRGB
#   ns["to_vertex"](low, tex)                                     # N64/3DS vertex colors
#
# `obj` is an object, its name, or a list of them (`atlas`: one texture).
# Regions are the INT FACE attribute `region` with `trino_regions` (body_tools);
# an object without them is one region with its own name. A pattern "face",
# "upper_arm" (both sides), "upper_arm_l" or "eye*" names them.
#
# Color: textures and every color given here are sRGB 0..255; vertex colors
# are written linear (the bake converts back). Meters, Z up, facing -Y.
# Nothing moves a vertex. Same mesh and sheet give the same bytes.
import bpy, fnmatch, heapq, json, math, os, struct, zlib
import numpy as np
from mathutils import Vector
from mathutils.bvhtree import BVHTree
from mathutils.kdtree import KDTree

# Regions of `body_tools.body` that one chart can hold (`seams="parts"`).
PAINT_PARTS = {
    "torso": ["pelvis", "waist", "chest", "shoulder", "crotch"],
    "arm_l": ["shoulder_l", "upper_arm_l", "elbow_l", "forearm_l", "wrist_l"],
    "arm_r": ["shoulder_r", "upper_arm_r", "elbow_r", "forearm_r", "wrist_r"],
    "leg_l": ["thigh_l", "knee_l", "shin_l", "ankle_l"],
    "leg_r": ["thigh_r", "knee_r", "shin_r", "ankle_r"],
    "foot_l": ["heel_l", "foot_l", "ball_l", "toes_l"],
    "foot_r": ["heel_r", "foot_r", "ball_r", "toes_r"],
}
UNSEEN = (255, 0, 255)  # what a texel nobody saw holds, with alpha 0


def _pt_list(objs):
    objs = [objs] if isinstance(objs, (str, bpy.types.Object)) else list(objs)
    return [bpy.data.objects[o] if isinstance(o, str) else o for o in objs]


def _pt_is(name, patterns):
    if patterns is None:
        return True
    pats = [patterns] if isinstance(patterns, str) else patterns
    stem = name[:-2] if name[-2:] in ("_l", "_r") else name
    return any(p in (name, stem) or fnmatch.fnmatchcase(name, p) for p in pats)


def _pt_norm(v):
    return v / (np.linalg.norm(v, axis=-1, keepdims=True) + 1e-20)


class _PtMesh:
    """The objects as one set of arrays in world space."""

    def __init__(self, objs):
        self.objs = _pt_list(objs)
        bpy.context.view_layer.update()
        co, lvert, lnrm, faces, floops, fobj, freg, tris, tface = [], [], [], [], [], [], [], [], []
        self.loop_start = []
        nv = nl = 0
        for oi, o in enumerate(self.objs):
            me = o.data
            M = np.array(o.matrix_world, float)
            v = np.empty(len(me.vertices) * 3, np.float32)
            me.vertices.foreach_get("co", v)
            co.append(v.reshape(-1, 3).astype(float) @ M[:3, :3].T + M[:3, 3])
            n = np.empty(len(me.loops) * 3, np.float32)
            me.corner_normals.foreach_get("vector", n)
            lnrm.append(_pt_norm(n.reshape(-1, 3).astype(float) @ np.linalg.inv(M[:3, :3])))
            lv = np.empty(len(me.loops), np.int32)
            me.loops.foreach_get("vertex_index", lv)
            lvert.append(lv + nv)
            names = json.loads(o["trino_regions"]) if "trino_regions" in o else None
            att = me.attributes.get("region")
            if names and att:
                r = np.empty(len(me.polygons), np.int32)
                att.data.foreach_get("value", r)
                freg += [names[i] for i in r]
            else:
                freg += [o.name] * len(me.polygons)
            first_face = len(faces)
            for p in me.polygons:
                faces.append(tuple(int(i) + nv for i in p.vertices))
                floops.append(range(p.loop_start + nl, p.loop_start + p.loop_total + nl))
                fobj.append(oi)
            me.calc_loop_triangles()
            for t in me.loop_triangles:
                tris.append([i + nl for i in t.loops])
                tface.append(t.polygon_index + first_face)
            self.loop_start.append((nl, len(me.loops)))
            nv += len(me.vertices)
            nl += len(me.loops)
        self.co = np.concatenate(co)
        self.loop_vert = np.concatenate(lvert)
        self.loop_nrm = np.concatenate(lnrm)
        self.faces, self.face_loops, self.face_obj, self.face_region = faces, floops, fobj, freg
        self.tri_loops = np.array(tris, int).reshape(-1, 3)
        self.tri_face = np.array(tface, int)
        self.tri_verts = self.loop_vert[self.tri_loops]
        P = self.co[self.tri_verts]
        cross = np.cross(P[:, 1] - P[:, 0], P[:, 2] - P[:, 0])
        self.tri_area = 0.5 * np.linalg.norm(cross, axis=1)
        self.tri_nrm = _pt_norm(cross)
        n = len(faces)
        self.face_area = np.bincount(self.tri_face, self.tri_area, n)
        self.face_nrm = np.zeros((n, 3))
        for k in range(3):
            self.face_nrm[:, k] = np.bincount(self.tri_face, cross[:, k], n)
        self.face_nrm = _pt_norm(self.face_nrm)
        self.face_center = np.array([self.co[list(f)].mean(0) for f in faces])
        self.edges = {}
        for i, f in enumerate(faces):
            for a, b in zip(f, f[1:] + f[:1]):
                self.edges.setdefault((min(a, b), max(a, b)), []).append(i)

    def uvs(self):
        """(loops, 2) from each object's active UV layer."""
        out = []
        for o in self.objs:
            layer = o.data.uv_layers.active
            if layer is None:
                raise ValueError(f"{o.name} has no UVs: run unwrap first")
            a = np.empty(len(o.data.loops) * 2, np.float32)
            layer.uv.foreach_get("vector", a)
            out.append(a.reshape(-1, 2).astype(float))
        return np.concatenate(out)


# ---- rasterizer -------------------------------------------------------------
def _pt_raster(pts, w, h):
    """Pixels whose center lies in each triangle of `pts` (t, 3, 2 in pixels):
    (pixel index, triangle, barycentric), in triangle order."""
    lo, hi = pts.min(1), pts.max(1)
    x0 = np.clip(np.ceil(lo[:, 0] - 0.5 - 1e-6), 0, w).astype(int)
    x1 = np.clip(np.floor(hi[:, 0] - 0.5 + 1e-6), -1, w - 1).astype(int)
    y0 = np.clip(np.ceil(lo[:, 1] - 0.5 - 1e-6), 0, h).astype(int)
    y1 = np.clip(np.floor(hi[:, 1] - 0.5 + 1e-6), -1, h - 1).astype(int)
    a, b, c = pts[:, 0], pts[:, 1], pts[:, 2]
    det = (b[:, 0] - a[:, 0]) * (c[:, 1] - a[:, 1]) - (c[:, 0] - a[:, 0]) * (b[:, 1] - a[:, 1])
    nx, ny = np.maximum(x1 - x0 + 1, 0), np.maximum(y1 - y0 + 1, 0)
    count = np.where(np.abs(det) > 1e-9, nx * ny, 0)
    tri = np.repeat(np.arange(len(pts)), count)
    k = np.arange(len(tri)) - np.repeat(np.cumsum(count) - count, count)
    px, py = x0[tri] + k % np.maximum(nx[tri], 1), y0[tri] + k // np.maximum(nx[tri], 1)
    dx, dy = px + 0.5 - a[tri, 0], py + 0.5 - a[tri, 1]
    u = (dx * (c[tri, 1] - a[tri, 1]) - dy * (c[tri, 0] - a[tri, 0])) / det[tri]
    v = (dy * (b[tri, 0] - a[tri, 0]) - dx * (b[tri, 1] - a[tri, 1])) / det[tri]
    bary = np.stack([1 - u - v, u, v], 1)
    ok = (bary >= -1e-6).all(1)
    return (py * w + px)[ok], tri[ok], bary[ok]


def _pt_layers(M, uv, size):
    """The texture's texels on the surface: a main layer (the left side first)
    and the texels a second place of the surface shares (mirrored halves)."""
    pts = uv[M.tri_loops].copy()
    pts[..., 1] = 1 - pts[..., 1]
    pix, tri, bary = _pt_raster(pts * size, size, size)
    second = (M.face_center[M.tri_face, 0] < -1e-5)[tri]
    order = np.lexsort((tri, second, pix))
    pix, tri, bary = pix[order], tri[order], bary[order]
    pos = np.einsum("ij,ijk->ik", bary, M.co[M.tri_verts[tri]])
    first = np.ones(len(pix), bool)
    first[1:] = pix[1:] != pix[:-1]
    head = np.maximum.accumulate(np.where(first, np.arange(len(pix)), 0))
    other = ~first & (np.linalg.norm(pos - pos[head], axis=1) > 2e-3)
    at = np.nonzero(other)[0]
    at = at[np.unique(pix[at], return_index=True)[1]]

    def layer(sel):
        t, b = tri[sel], bary[sel]
        nrm = _pt_norm(np.einsum("ij,ijk->ik", b, M.loop_nrm[M.tri_loops[t]]))
        return {"pix": pix[sel], "tri": t, "face": M.tri_face[t], "bary": b, "pos": pos[sel], "nrm": nrm}

    return layer(np.nonzero(first)[0]), layer(at)


def _pt_grow(color, have, steps, w):
    """Colors spread into the texels around them that `have` none (the gutter)."""
    color, have = color.reshape(w, -1, 3).copy(), have.reshape(w, -1).copy()
    for _ in range(steps):
        if have.all():
            break
        acc, n = np.zeros_like(color), np.zeros(have.shape)
        for ax, step in ((0, 1), (0, -1), (1, 1), (1, -1)):
            h = np.roll(have, step, ax)
            h[(0 if step > 0 else -1,) if ax == 0 else (slice(None), 0 if step > 0 else -1)] = False
            acc += np.roll(color, step, ax) * h[..., None]
            n += h
        new = ~have & (n > 0)
        color[new] = acc[new] / n[new][:, None]
        have |= new
    return color.reshape(-1, 3), have.reshape(-1)


# ---- files --------------------------------------------------------------------
def _pt_write_png(path, a):
    """8 bits, RGB or RGBA, row 0 at the top; no metadata, so same bytes."""
    h, w, c = a.shape
    raw = np.concatenate([np.zeros((h, 1), np.uint8), a.reshape(h, -1)], 1).tobytes()

    def chunk(k, b):
        return struct.pack(">I", len(b)) + k + b + struct.pack(">I", zlib.crc32(k + b))

    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6 if c == 4 else 2, 0, 0, 0))
                + chunk(b"IDAT", zlib.compress(raw, 6)) + chunk(b"IEND", b""))
    return path


def _pt_read_image(path):
    """(h, w, 4) floats 0..1 as stored (sRGB), row 0 at the top."""
    img = bpy.data.images.load(os.path.abspath(path), check_existing=False)
    w, h = img.size
    a = np.empty(w * h * 4, np.float32)
    img.pixels.foreach_get(a)
    bpy.data.images.remove(img)
    return a.reshape(h, w, 4)[::-1].astype(float)


def _pt_linear(c):
    return np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4)


def _pt_srgb(c):
    return np.where(c <= 0.0031308, c * 12.92, 1.055 * np.clip(c, 0, None) ** (1 / 2.4) - 0.055)


def _pt_oklab(c):
    a = _pt_linear(np.asarray(c, float)) @ np.array([[0.4122214708, 0.2119034982, 0.0883024619],
                                                     [0.5363325363, 0.6806995451, 0.2817188376],
                                                     [0.0514459929, 0.1073969566, 0.6299787005]])
    return np.cbrt(a) @ np.array([[0.2104542553, 1.9779984951, 0.0259040371], [0.7936177850, -2.4285922050, 0.7827717662],
                                  [-0.0040720468, 0.4505937099, -0.8086757660]])


# ---- flattening one chart -----------------------------------------------------
class _PtChart:
    """Faces with their own copy of the vertices: split where an edge is cut."""

    def __init__(self, M, faces, cuts):
        inside = set(faces)
        parent = {l: l for f in faces for l in M.face_loops[f]}

        def root(l):
            while parent[l] != l:
                parent[l] = l = parent[parent[l]]
            return l

        self.inner = []  # edges two faces of the chart share and nobody cut
        for f in faces:
            vs = M.faces[f]
            for a, b in zip(vs, vs[1:] + vs[:1]):
                key = (min(a, b), max(a, b))
                adj = M.edges[key]
                if key in cuts or len(adj) != 2 or adj[0] != f or adj[1] not in inside:
                    continue
                self.inner.append((key, adj[0], adj[1]))
                for v in key:
                    la = next(l for l in M.face_loops[adj[0]] if M.loop_vert[l] == v)
                    lb = next(l for l in M.face_loops[adj[1]] if M.loop_vert[l] == v)
                    x, y = root(la), root(lb)
                    parent[max(x, y)] = min(x, y)
        ids = {r: i for i, r in enumerate(sorted({root(l) for l in parent}))}
        self.M, self.faces = M, list(faces)
        self.of_loop = {l: ids[root(l)] for l in parent}
        self.vert = np.zeros(len(ids), int)  # mesh vertex of each chart vertex
        for l, i in self.of_loop.items():
            self.vert[i] = M.loop_vert[l]
        self.P = M.co[self.vert]
        self.tris = np.nonzero(np.isin(M.tri_face, self.faces))[0]
        self.T = np.array([[self.of_loop[l] for l in M.tri_loops[t]] for t in self.tris], int)

    def components(self):
        link = {f: [] for f in self.faces}
        for _, a, b in self.inner:
            link[a].append(b)
            link[b].append(a)
        seen, out = set(), []
        for f in self.faces:
            if f in seen:
                continue
            todo, comp = [f], []
            seen.add(f)
            while todo:
                x = todo.pop()
                comp.append(x)
                for y in link[x]:
                    if y not in seen:
                        seen.add(y)
                        todo.append(y)
            out.append(sorted(comp))
        return out

    def loops(self):
        """Border loops as lists of chart vertices, the longest first."""
        count = {}
        for f in self.faces:
            v = [self.of_loop[l] for l in self.M.face_loops[f]]
            for a, b in zip(v, v[1:] + v[:1]):
                count.setdefault((min(a, b), max(a, b)), []).append((a, b))
        nxt = {}
        for used in count.values():
            if len(used) == 1:
                nxt.setdefault(used[0][0], []).append(used[0][1])
        out = []
        while nxt:
            start = v = min(nxt)
            loop = []
            while v in nxt:
                loop.append(v)
                w = nxt[v].pop()
                if not nxt[v]:
                    del nxt[v]
                v = w
                if v == start:
                    break
            out.append(loop)
        size = lambda l: sum(np.linalg.norm(self.P[a] - self.P[b]) for a, b in zip(l, l[1:] + l[:1]))
        return sorted(out, key=lambda l: (-round(float(size(l)), 9), l[0]))


def _pt_local(P, T):
    """Each triangle flat in its own plane: (t, 3, 2)."""
    e1, e2 = P[T[:, 1]] - P[T[:, 0]], P[T[:, 2]] - P[T[:, 0]]
    x1 = np.linalg.norm(e1, axis=1) + 1e-12
    x2 = (e1 * e2).sum(1) / x1
    y2 = np.linalg.norm(np.cross(e1, e2), axis=1) / x1
    X = np.zeros((len(T), 3, 2))
    X[:, 1, 0], X[:, 2, 0], X[:, 2, 1] = x1, x2, np.maximum(y2, 1e-9)
    return X


def _pt_lscm(X, T, n, border):
    z = X[..., 0] + 1j * X[..., 1]
    W = np.stack([z[:, 2] - z[:, 1], z[:, 0] - z[:, 2], z[:, 1] - z[:, 0]], 1)
    W /= np.sqrt(np.abs(X[:, 1, 0] * X[:, 2, 1]))[:, None] + 1e-12
    A = np.zeros((len(T), n), complex)
    np.add.at(A, (np.arange(len(T))[:, None], T), W)
    return A, border


def _pt_arap(P, T, border, steps=60):
    """A conformal start (LSCM), then as-rigid-as-possible: (n, 2)."""
    n = len(P)
    X = _pt_local(P, T)
    A, _ = _pt_lscm(X, T, n, border)
    far = lambda i: int(border[np.argmax(np.linalg.norm(P[border] - P[i], axis=1))])
    p0 = far(border[0])
    p1 = far(p0)
    free = [i for i in range(n) if i not in (p0, p1)]
    u = np.zeros(n, complex)
    u[p1] = np.linalg.norm(P[p1] - P[p0])
    if free:
        Af = A[:, free]
        N = Af.conj().T @ Af + np.eye(len(free)) * 1e-10
        u[free] = np.linalg.solve(N, -Af.conj().T @ (A[:, [p0, p1]] @ u[[p0, p1]]))
    U = np.stack([u.real, u.imag], 1)
    # ARAP: cotangent weights, a rotation a triangle, one linear solve a step.
    I = T[:, [1, 2, 0]].ravel()
    J = T[:, [2, 0, 1]].ravel()
    a = X[:, [1, 2, 0]] - X
    b = X[:, [2, 0, 1]] - X
    cot = (a * b).sum(2) / (np.abs(a[..., 0] * b[..., 1] - a[..., 1] * b[..., 0]) + 1e-12)
    w = np.clip(cot, 1e-3, 1e3)
    wdX = w[..., None] * (X[:, [2, 0, 1]] - X[:, [1, 2, 0]])
    L = sum(s * np.bincount(i * n + j, w.ravel(), n * n) for i, j, s in ((I, I, 1), (J, J, 1), (I, J, -1), (J, I, -1)))
    inv = np.linalg.inv(L.reshape(n, n)[1:, 1:] + np.eye(n - 1) * 1e-12)
    for _ in range(steps):
        du = U[J] - U[I]
        S = du.reshape(-1, 3, 2).transpose(0, 2, 1) @ wdX
        c, s = S[:, 0, 0] + S[:, 1, 1], S[:, 1, 0] - S[:, 0, 1]
        r = np.hypot(c, s) + 1e-20
        c, s = c / r, s / r
        R = np.empty((len(r), 2, 2))
        R[:, 0, 0], R[:, 0, 1], R[:, 1, 0], R[:, 1, 1] = c, -s, s, c
        push = (wdX @ R.transpose(0, 2, 1)).reshape(-1, 2)
        rhs = np.stack([np.bincount(J, push[:, k], n) - np.bincount(I, push[:, k], n) for k in (0, 1)], 1)
        last, U = U, np.concatenate([np.zeros((1, 2)), inv @ rhs[1:]])
        if np.abs((U - U[0]) - (last - last[0])).max() < 1e-5:
            break
    return U


def _pt_stretch(X, U, T):
    """Singular values (t, 2) of surface -> UV, and which triangles flipped."""
    dU = np.stack([U[T[:, 1]] - U[T[:, 0]], U[T[:, 2]] - U[T[:, 0]]], 2)
    dX = np.stack([X[:, 1], X[:, 2]], 2)
    Jm = dU @ np.linalg.inv(dX)
    return np.linalg.svd(Jm, compute_uv=False), np.linalg.det(Jm) < 0


def _pt_score(chart, U):
    """UVs scaled to the surface's area, the worst stretch and the flips."""
    X = _pt_local(chart.P, chart.T)
    area = chart.M.tri_area[chart.tris]
    d = U[chart.T]
    e, f = d[:, 1] - d[:, 0], d[:, 2] - d[:, 0]
    signed = 0.5 * (e[:, 0] * f[:, 1] - e[:, 1] * f[:, 0])
    if signed.sum() < 0:
        U = U * [-1, 1]
    U = U * math.sqrt(area.sum() / (np.abs(signed).sum() + 1e-20))
    s, flip = _pt_stretch(X, U, chart.T)
    real = area > 1e-9
    stretch = np.maximum(s[:, 0], 1 / (s[:, 1] + 1e-12))[real]
    return U, float(stretch.max()) if len(stretch) else 1.0, int(flip[real].sum())


def _pt_folds(chart, U, res=224):
    """Pixels of a small picture of the chart that two faces both claim."""
    span = float(np.ptp(U, axis=0).max()) + 1e-9
    pts = (U - U.min(0))[chart.T] * ((res - 1) / span)
    pix, tri, bary = _pt_raster(pts, res, res)
    deep = bary.min(1) > 0.03
    pix, face = pix[deep], chart.M.tri_face[chart.tris][tri[deep]]
    if not len(pix):
        return 0
    key = np.sort(pix.astype(np.int64) * len(chart.M.faces) + face)
    both = key // len(chart.M.faces)
    pairs = 1 + int((key[1:] != key[:-1]).sum())
    return pairs - (1 + int((both[1:] != both[:-1]).sum()))


def _pt_grid(chart):
    """Integer (column, row) of each chart vertex if the chart is a full
    rectangle of quads, else None."""
    quads = [[chart.of_loop[l] for l in chart.M.face_loops[f]] for f in chart.faces]
    if any(len(q) != 4 for q in quads):
        return None
    by_edge = {}
    for i, q in enumerate(quads):
        for k in range(4):
            by_edge[(q[k], q[(k + 1) % 4])] = (i, k)
    at = {v: np.array(c) for v, c in zip(quads[0], ((0, 0), (1, 0), (1, 1), (0, 1)))}
    done, todo = {0}, [0]
    while todo:
        q = quads[todo.pop()]
        for k in range(4):
            a, b = q[k], q[(k + 1) % 4]
            hit = by_edge.get((b, a))
            if hit is None or hit[0] in done:
                continue
            step = at[b] - at[q[(k + 2) % 4]]
            j, m = hit
            other = quads[j]
            for v, c in ((other[(m + 2) % 4], at[a] + step), (other[(m + 3) % 4], at[b] + step)):
                if v in at and (at[v] != c).any():
                    return None
                at[v] = c
            done.add(j)
            todo.append(j)
    if len(done) != len(quads) or len(at) != len(chart.P):
        return None
    g = np.array([at[i] for i in range(len(chart.P))])
    g -= g.min(0)
    nx, ny = g.max(0)
    if len({tuple(x) for x in g}) != len(g) or len(g) != (nx + 1) * (ny + 1) or len(quads) != nx * ny:
        return None
    return g


def _pt_strip(chart, g):
    """A grid laid out with straight rows: each as long as it is on the surface,
    centered. The better of the two ways to call a direction `row`."""
    out = []
    for i, j in ((0, 1), (1, 0)):
        nx, ny = g[:, i].max(), g[:, j].max()
        ids = np.zeros((ny + 1, nx + 1), int)
        ids[g[:, j], g[:, i]] = np.arange(len(g))
        P = chart.P[ids]
        x = np.concatenate([np.zeros((ny + 1, 1)), np.cumsum(np.linalg.norm(np.diff(P, axis=1), axis=2), 1)], 1)
        x -= x[:, -1:] / 2
        y = np.concatenate([[0], np.cumsum(np.linalg.norm(np.diff(P, axis=0), axis=2).mean(1))])
        U = np.zeros((len(g), 2))
        U[ids, 0], U[ids, 1] = x, y[:, None]
        out.append(_pt_score(chart, U))
    return min(out, key=lambda r: (r[2], r[1]))


def _pt_upright(chart, U, straight):
    """Turned so that the surface's up is up in the texture, unless that box is
    much larger than the smallest one (a slanted limb). Straight rows only turn
    by quarters."""
    X = chart.P[chart.T]
    dU = np.stack([U[chart.T[:, 1]] - U[chart.T[:, 0]], U[chart.T[:, 2]] - U[chart.T[:, 0]]], 1)
    dz = X[:, 1:, 2] - X[:, :1, 2]
    det = dU[:, 0, 0] * dU[:, 1, 1] - dU[:, 0, 1] * dU[:, 1, 0]
    ok = np.abs(det) > 1e-12
    grad = np.linalg.solve(dU[ok], dz[ok][..., None])[..., 0]
    g = (grad * chart.M.tri_area[chart.tris][ok][:, None]).sum(0) / (chart.M.tri_area[chart.tris].sum() + 1e-20)
    box = lambda t: float(np.prod(np.ptp(U @ _pt_turn(t).T, axis=0)))
    up = math.pi / 2 - math.atan2(g[1], g[0]) if np.linalg.norm(g) >= 0.15 else 0.0
    if straight:
        return U @ _pt_turn(round(up / (math.pi / 2)) * math.pi / 2).T
    turns = [math.radians(a) for a in range(0, 360, 3)]
    small = min(turns, key=lambda t: (round(box(t), 10), round(abs(math.remainder(t - up, 2 * math.pi)), 6)))
    if np.linalg.norm(g) >= 0.15 and box(up) <= 1.15 * box(small):
        small = up
    return U @ _pt_turn(small).T


def _pt_turn(a):
    c, s = math.cos(a), math.sin(a)
    return np.array([[c, -s], [s, c]])


# ---- where to cut -------------------------------------------------------------
def _pt_inside(chart):
    """The way the seam of a limb should face: toward the body and down, or
    the back for what stands on the middle."""
    area = chart.M.face_area[chart.faces]
    c = (chart.M.face_center[chart.faces] * area[:, None]).sum(0) / area.sum()
    if abs(c[0]) < 0.03:
        return np.array([0.0, 1.0, 0.0])
    return _pt_norm(np.array([-math.copysign(1.0, c[0]), 0.0, -0.6]))


def _pt_tube_seam(chart, loops):
    """Edges from one border to the other on the inside: straight across the
    quads when that reaches, the cheapest path when not."""
    M, want = chart.M, _pt_inside(chart)
    ends = [{int(chart.vert[i]) for i in loops[0]}, {int(chart.vert[i]) for i in loops[1]}]
    link, around = {}, {}
    for key, a, b in chart.inner:
        n = _pt_norm(M.face_nrm[a] + M.face_nrm[b])
        cost = float(np.linalg.norm(M.co[key[0]] - M.co[key[1]]) * (1 + 4 * (1 - np.dot(n, want))))
        for v, w in (key, key[::-1]):
            link.setdefault(v, []).append((w, cost, (a, b)))
    for f in chart.faces:
        for v in M.faces[f]:
            around[v] = around.get(v, 0) + 1
    best = None
    for start in sorted(ends[0]):
        for w, cost, sides in link.get(start, ()):
            path, total, v = [(min(start, w), max(start, w))], cost, w
            prev = sides
            for _ in range(len(chart.faces)):
                if v in ends[1] or v in ends[0] or around.get(v) != 4:
                    break
                ahead = [e for e in link.get(v, ()) if not set(e[2]) & set(prev)]
                if len(ahead) != 1:
                    break
                w2, cost, prev = ahead[0]
                path.append((min(v, w2), max(v, w2)))
                total, v = total + cost, w2
            if v in ends[1] and (best is None or total < best[0]):
                best = (total, path)
    if best:
        return best[1]
    heap = [(0.0, v, []) for v in sorted(ends[0])]
    seen = set()
    heapq.heapify(heap)
    while heap:
        total, v, path = heapq.heappop(heap)
        if v in ends[1]:
            return path
        if v in seen:
            continue
        seen.add(v)
        for w, cost, _ in link.get(v, ()):
            if w not in seen:
                heapq.heappush(heap, (total + cost, w, path + [(min(v, w), max(v, w))]))
    return []


def _pt_halves(chart, closed):
    """Edges that split a chart in two: front and back for a closed one, else
    the two ways its faces look."""
    M, faces = chart.M, chart.faces
    n = M.face_nrm[faces]
    if closed:
        side = n[:, 1] <= 0
        if side.all() or not side.any():
            side = n[:, 0] >= 0
    else:
        a = int(np.argmin(n @ _pt_norm(n.sum(0))))
        b = int(np.argmin(n @ n[a]))
        centers = n[[a, b]]
        for _ in range(6):
            side = n @ centers[0] >= n @ centers[1]
            if side.all() or not side.any():
                break
            centers = _pt_norm(np.stack([n[side].sum(0), n[~side].sum(0)]))
    label = dict(zip(faces, side))
    return [key for key, a, b in chart.inner if label[a] != label[b]]


def _pt_flatten(M, faces, cuts, limit):
    """Charts of `faces` as (chart, uv in meters, straight?), cut until none
    stretches more than `limit` (or no cut is left to try)."""
    out, todo = [], [(sorted(faces), 0)]
    while todo:
        faces, depth = todo.pop(0)
        chart = _PtChart(M, faces, cuts)
        comps = chart.components()
        if len(comps) > 1:
            todo += [(c, depth) for c in comps]
            continue
        loops = chart.loops()
        if not loops:
            new = _pt_halves(chart, True)
            if new:
                cuts.update(new)
                todo.append((faces, depth + 1))
                continue
            raise ValueError("a closed chart could not be cut")
        border = np.array(sorted({v for l in loops for v in l}))
        U, worst, flips = _pt_score(chart, _pt_arap(chart.P, chart.T, border))
        straight = False
        grid = _pt_grid(chart) if len(loops) == 1 else None
        if grid is not None:
            V, w2, f2 = _pt_strip(chart, grid)
            if f2 <= flips and w2 <= max(limit, worst * 1.1):
                U, worst, flips, straight = V, w2, f2, True
        if (worst > limit or flips or _pt_folds(chart, U) > 3) and depth < 8 and len(faces) > 1:
            new = _pt_tube_seam(chart, loops) if len(loops) > 1 else []
            new = [e for e in new if e not in cuts] or _pt_halves(chart, False)
            if new:
                cuts.update(new)
                todo.append((faces, depth + 1))
                continue
        out.append((chart, _pt_upright(chart, U, straight), straight))
    return out


# ---- packing ------------------------------------------------------------------
def _pt_outline(U, loops, step):
    """Points along the chart's border, at most `step` apart."""
    E = np.array([(l[i - 1], l[i]) for l in loops for i in range(len(l))])
    a, b = U[E[:, 0]], U[E[:, 1]]
    count = np.ceil(np.linalg.norm(b - a, axis=1) / step).astype(int) + 1
    edge = np.repeat(np.arange(len(E)), count)
    t = (np.arange(len(edge)) - np.repeat(np.cumsum(count) - count, count)) / np.maximum(count - 1, 1)[edge]
    return a[edge] + (b - a)[edge] * t[:, None]


def _pt_profile(q, margin):
    """(bottom, top) of each texel column of a shape's outline, margin included."""
    q = q - q.min(0) + margin
    col = q[:, 0].astype(int)
    w = int(math.ceil(float(q[:, 0].max()))) + margin + 1
    lo, hi = np.full(w, 1e9), np.full(w, -1e9)
    np.minimum.at(lo, col, q[:, 1])
    np.maximum.at(hi, col, q[:, 1])
    view = np.lib.stride_tricks.sliding_window_view
    lo = view(np.pad(lo, margin, constant_values=1e9), 2 * margin + 1).min(1)
    hi = view(np.pad(hi, margin, constant_values=-1e9), 2 * margin + 1).max(1)
    return np.floor(lo - margin).astype(int), np.ceil(hi + margin).astype(int)


def _pt_pack(shapes, size, margin):
    """Skyline packing of outlines (texels), each in one of four quarter turns,
    its underside against what is there: [(x, y, quarter)] in the shapes'
    order, x and y of the turned shape's low corner, or None."""
    order = sorted(range(len(shapes)), key=lambda i: (-float(np.ptp(shapes[i], axis=0).max()),
                                                      -float(np.prod(np.ptp(shapes[i], axis=0))), i))
    sky = np.zeros(size, int)
    out = [None] * len(shapes)
    for i in order:
        best = None
        for quarter in range(4):
            bottom, top = _pt_profile(shapes[i] @ _pt_turn(quarter * math.pi / 2).T, margin)
            w = len(bottom)
            if w > size:
                continue
            ys = np.maximum((np.lib.stride_tricks.sliding_window_view(sky, w) - bottom).max(1), 0)
            x = int(np.argmin(ys))
            y = int(ys[x])
            high = y + int(top.max())
            if high <= size and (best is None or (high, x) < best[0]):
                best = ((high, x), x, y, quarter, top)
        if best is None:
            return None
        _, x, y, quarter, top = best
        sky[x:x + len(top)] = np.maximum(sky[x:x + len(top)], y + top)
        out[i] = (x, y, quarter)
    return out


def unwrap(obj, seams="regions", density=None, mirror=False, per_region=None, size=1024, margin=4, limit=1.5):
    """UVs for the object(s), one texture of `size`.

    seams: "regions" (every border of a region), "parts" (`PAINT_PARTS`: one
    strip a sleeve) or {name: [patterns]} of regions one chart may hold.
    Tubes are cut on their inside and laid with straight rows.
    density: pixels per meter of a region at multiplier 1; None takes the most
    that fits. per_region: {pattern: multiplier}. mirror: True, or patterns:
    the right side's faces use the texels of the left side's.
    limit: a chart is cut again while it stretches more than this.

    Stretch of a triangle: the most any direction on the surface is longer or
    shorter in the texture than planned (1.0 = exactly the plan). Report:
    per region planned and real px/m, worst and mean stretch; waste."""
    M = _PtMesh(obj)
    n = len(M.faces)
    groups = PAINT_PARTS if seams == "parts" else (seams if isinstance(seams, dict) else {})

    def group(name):
        return next((g for g, pats in groups.items() if name in pats), name)

    mult = np.ones(n)
    for f, name in enumerate(M.face_region):
        for pat, k in (per_region or {}).items():
            if _pt_is(name, pat):
                mult[f] = k
    key = [(group(M.face_region[f]), float(mult[f]), M.face_obj[f]) for f in range(n)]
    twin = {}  # face of the right side -> its mirror on the left
    if mirror:
        kd = KDTree(len(M.co))
        for i, c in enumerate(M.co):
            kd.insert(c, i)
        kd.balance()
        other = [kd.find((-c[0], c[1], c[2])) for c in M.co]
        other = [i if d < 1e-4 else -1 for _, i, d in other]
        by_verts = {frozenset(f): i for i, f in enumerate(M.faces)}
        for f in range(n):
            if M.face_center[f, 0] >= -1e-5 or (mirror is not True and not _pt_is(M.face_region[f], mirror)):
                continue
            g = by_verts.get(frozenset(other[v] for v in M.faces[f]))
            if g is not None and g != f and mult[g] == mult[f]:
                twin[f] = (g, {v: other[v] for v in M.faces[f]})
    cuts = {e for e, adj in M.edges.items()
            if len(adj) != 2 or key[adj[0]] != key[adj[1]] or (adj[0] in twin) != (adj[1] in twin)}
    by_key = {}
    for f in range(n):
        if f not in twin:
            by_key.setdefault(key[f], []).append(f)
    charts = []
    for k in by_key:
        charts += _pt_flatten(M, by_key[k], cuts, limit)

    k_of = [float(mult[c.faces[0]]) for c, _, _ in charts]
    scaled = [(U - U.min(0)) * k for (_, U, _), k in zip(charts, k_of)]
    area = sum(float(c.M.tri_area[c.tris].sum()) * k * k for (c, _, _), k in zip(charts, k_of))
    hi = size / math.sqrt(area)  # every texel used: no packing can beat it
    lines = [_pt_outline(q, c.loops(), 0.7 / hi) for q, (c, _, _) in zip(scaled, charts)]

    def pack(d):
        return _pt_pack([x * d for x in lines], size, margin)

    if density is None:
        lo, best = 0.2 * hi, None
        while lo > 1e-3 * hi:
            best = pack(lo)
            if best is not None:
                break
            hi, lo = lo, lo * 0.5
        if best is not None:
            for _ in range(8):
                mid = 0.5 * (lo + hi)
                found = pack(mid)
                if found:
                    lo, best = mid, found
                else:
                    hi = mid
        density, placed = math.floor(lo * 10) / 10, best
        placed = (pack(density) if density > 0 else None) or placed
        if placed is None:
            raise ValueError(f"{len(charts)} charts do not fit {size} texels with a margin of {margin}")
    else:
        placed = pack(density) if density <= hi else None
        if placed is None:
            raise ValueError(f"{density} px/m does not fit {size} texels")

    loop_uv = np.zeros((len(M.loop_vert), 2))
    for (chart, _, _), q, line, (x, y, quarter) in zip(charts, scaled, lines, placed):
        turn = _pt_turn(quarter * math.pi / 2).T
        q = q * density @ turn
        q += (x + margin, y + margin) - (line * density @ turn).min(0)
        for l, i in chart.of_loop.items():
            loop_uv[l] = q[i] / size
    loop_uv = np.round(loop_uv, 6)
    for f, (g, vmap) in twin.items():
        for l in M.face_loops[f]:
            v = vmap[int(M.loop_vert[l])]
            loop_uv[l] = next(loop_uv[m] for m in M.face_loops[g] if M.loop_vert[m] == v)
    for o, (start, count) in zip(M.objs, M.loop_start):
        layer = o.data.uv_layers.active or o.data.uv_layers.new(name="UVMap")
        layer.uv.foreach_set("vector", loop_uv[start:start + count].astype(np.float32).ravel())
        o.data.update()
    report = _pt_uv_report(M, loop_uv, size, density, mult, set(twin))
    report.update(charts=len(charts), straight=sum(1 for c in charts if c[2]), mirrored_faces=len(twin))
    return report


def atlas(objs, size=1024, **kw):
    """Several objects in one texture: `unwrap` over all of them."""
    return unwrap(objs, size=size, **kw)


def _pt_uv_report(M, loop_uv, size, density, mult, copied):
    uv = loop_uv[M.tri_loops] * size
    X = _pt_local(M.co, M.tri_verts)
    U = uv.reshape(-1, 2)
    T = np.arange(len(U)).reshape(-1, 3)
    e, f = uv[:, 1] - uv[:, 0], uv[:, 2] - uv[:, 0]
    texels = 0.5 * np.abs(e[:, 0] * f[:, 1] - e[:, 1] * f[:, 0])
    s, _ = _pt_stretch(X, U, T)
    plan = density * mult[M.tri_face]
    stretch = np.maximum(s[:, 0] / plan, plan / (s[:, 1] + 1e-9))
    own = np.array([t not in copied for t in M.tri_face])
    real = M.tri_area > 1e-9
    regions = {}
    for name in dict.fromkeys(M.face_region):
        sel = np.array([M.face_region[t] == name for t in M.tri_face]) & real
        if not sel.any():
            continue
        area = M.tri_area[sel]
        planned = float((plan[sel] * area).sum() / area.sum())
        got = math.sqrt(float(texels[sel].sum() / area.sum()))
        regions[name] = {"planned_px_per_m": round(planned, 1), "px_per_m": round(got, 1),
                         "density_ratio": round(got / planned, 3),
                         "stretch_worst": round(float(stretch[sel].max()), 3),
                         "stretch_mean": round(float((stretch[sel] * area).sum() / area.sum()), 3),
                         "texels": int(round(float(texels[sel].sum())))}
    # Two faces of their own on one texel would paint each other.
    pts = loop_uv[M.tri_loops[own]].copy()
    pts[..., 1] = 1 - pts[..., 1]
    pix, tri, bary = _pt_raster(pts * size, size, size)
    face = M.tri_face[own][tri]
    deep = bary.min(1) > 0.02
    pairs = np.unique(np.stack([pix[deep], face[deep]], 1), axis=0)
    overlap = int(len(pairs) - len(np.unique(pairs[:, 0]))) if len(pairs) else 0
    covered = len(np.unique(pix))
    return {"size": size, "density_px_per_m": density, "waste_pct": round(100 * (1 - covered / size ** 2), 1),
            "overlap_texels": overlap, "regions": regions}


# ---- the texture --------------------------------------------------------------
class PaintTex:
    """A texture over the unwrapped object(s). `rgb` is sRGB 0..1 per texel,
    `seen` marks what a view or a paint op wrote; `unseen_mask` is the rest."""

    def __init__(self, obj, size):
        self.M = _PtMesh(obj)
        self.size = size
        self.main, self.alt = _pt_layers(self.M, self.M.uvs(), size)
        self.rgb = np.zeros((size * size, 3))
        self.seen = np.zeros(size * size, bool)
        self.cover = np.zeros(size * size, bool)
        self.cover[self.main["pix"]] = True
        count = np.bincount(self.main["tri"], minlength=len(self.M.tri_face))
        self.area = self.M.tri_area[self.main["tri"]] / count[self.main["tri"]]  # m2 a texel
        self.region = np.array(self.M.face_region)[self.main["face"]]

    @property
    def unseen_mask(self):
        return (self.cover & ~self.seen).reshape(self.size, self.size)

    def unseen(self):
        """{"unseen_pct": share of the surface nobody wrote, by region}."""
        miss = ~self.seen[self.main["pix"]]
        by = {}
        for name in dict.fromkeys(self.M.face_region):
            sel = self.region == name
            if not sel.any():
                continue
            share = float(self.area[sel & miss].sum() / self.area[sel].sum())
            if share > 0:
                by[str(name)] = round(100 * share, 2)
        return {"unseen_pct": round(100 * float(self.area[miss].sum() / self.area.sum()), 2), "unseen_by_region": by}

    def texels_of(self, obj=None, regions=None):
        """Which entries of `main` belong to these objects and regions."""
        sel = np.ones(len(self.main["pix"]), bool)
        if obj is not None:
            names = [o.name for o in _pt_list(obj)]
            ids = [i for i, o in enumerate(self.M.objs) if o.name in names]
            if len(ids) != len(names):
                raise ValueError(f"the texture does not hold {names}")
            sel &= np.isin(np.array(self.M.face_obj)[self.main["face"]], ids)
        if regions is not None:
            hit = [n for n in dict.fromkeys(self.M.face_region) if _pt_is(n, regions)]
            sel &= np.isin(self.region, hit)
        return sel

    def rgba(self):
        """(size, size, 4) bytes: written texels and their gutter opaque, what
        nobody saw magenta with alpha 0."""
        have = self.cover & self.seen
        color, grown = _pt_grow(self.rgb * have[:, None], have, 8, self.size)
        color[~grown] = color[have].mean(0) if have.any() else 0
        color[self.cover] = self.rgb[self.cover]
        out = np.full((self.size * self.size, 4), 255, np.uint8)
        out[:, :3] = np.clip(np.rint(color * 255), 0, 255)
        out[self.cover & ~self.seen] = (*UNSEEN, 0)
        return out.reshape(self.size, self.size, 4)

    def save(self, path):
        return _pt_write_png(path, self.rgba())


def canvas(obj, size=1024, color=None, image=None):
    """A texture to paint on: empty, of one color, or a saved PNG (alpha 0 =
    nobody wrote it)."""
    tex = PaintTex(obj, size)
    if color is not None:
        tex.rgb[:] = np.asarray(color, float) / 255
        tex.seen[:] = tex.cover
    if image is not None:
        a = _pt_read_image(image)
        if a.shape[:2] != (size, size):
            raise ValueError(f"{image} is {a.shape[1]}x{a.shape[0]}, not {size}x{size}")
        tex.rgb[:] = a[..., :3].reshape(-1, 3)
        tex.seen[:] = tex.cover & (a[..., 3].ravel() > 0.5)
    return tex


# ---- projection ---------------------------------------------------------------
# How much a view counts where several see one texel: the front first.
VIEW_PRIORITY = {"front": 4.0, "back": 2.0, "side": 1.0, "three_quarter": 1.0}


def _pt_box(a, r):
    """Sum over a (2r+1) square."""
    c = np.cumsum(np.cumsum(np.pad(a, ((r + 1, r), (r + 1, r))), 0), 1)
    d = 2 * r + 1
    return c[d:, d:] - c[:-d, d:] - c[d:, :-d] + c[:-d, :-d]


def _pt_dilate(mask, r):
    return _pt_box(mask.astype(float), r) > 0.5 if r > 0 else mask


def project(obj, sheet, views=None, size=1024, min_facing=0.25, sharpness=3.0, edge=2, feather=3,
            occluders=None, occlusion=True, background="corner"):
    """Colors from the sheet's cameras onto the unwrapped object(s):
    (PaintTex, report). `sheet` is a sheet.json path or its dict (views with
    azimuth_deg, rect_px, axis_px, ground_px; `image` beside the file).
    views: names, or {name: priority}; None takes every view of the sheet.
    A view writes a texel when the surface faces it (cosine over `min_facing`),
    no ray to the camera is blocked (`occluders` add objects that hide) and
    the pixel is not within `edge` of an outline of the mesh or of the paper.
    Weights: priority x angle^sharpness, faded over `feather` texels at the
    border of what a view sees. `background`: "corner" (the paper's color at
    the picture's corner; a transparent pixel always is) or None.
    What no view saw stays unwritten and is reported."""
    base = "."
    if isinstance(sheet, str):
        base = os.path.dirname(os.path.abspath(sheet))
        with open(sheet, encoding="utf-8") as f:
            sheet = json.load(f)
    if isinstance(sheet.get("views"), dict):
        # Accept a `ref_tools.model_sheet(...)` dict as well as a raw sheet.json.
        order = sheet.get("view_order") or list(sheet["views"])
        view_list = []
        for vname in order:
            entry = sheet["views"][vname]
            cam = entry["camera"]
            rx, ry, rw, rh = cam["rect_px"]
            view_list.append({
                "name": vname,
                "azimuth_deg": cam.get("azimuth_deg", cam.get("yaw_deg", 0.0)),
                "rect_px": [rx, ry, rw, rh],
                "axis_px": rx + cam["axis_px"],
                "ground_px": ry + cam["ground_px"],
                "px_per_m": cam.get("px_per_m", sheet.get("px_per_m")),
                "_rgba": entry.get("rgba"),
            })
        img_ref = sheet.get("image_path") or sheet.get("image")
        image = None if all(v["_rgba"] is not None for v in view_list) else _pt_read_image(
            img_ref if os.path.isabs(img_ref) else os.path.join(base, img_ref)
        )
    else:
        path = sheet["image"] if os.path.isabs(sheet["image"]) else os.path.join(base, sheet["image"])
        image = _pt_read_image(path)
        view_list = sheet["views"]
    names = [v["name"] for v in view_list]
    want = views if isinstance(views, dict) else {v: VIEW_PRIORITY.get(v, 1.0) for v in (views or names)}
    missing = set(want) - set(names)
    if missing:
        raise ValueError(f"the sheet has no view {sorted(missing)}")
    tex = PaintTex(obj, size)
    M = tex.M
    hide = _PtMesh(M.objs + [o for o in _pt_list(occluders or []) if o not in M.objs])
    bvh = BVHTree.FromPolygons(hide.co.tolist(), hide.tri_verts.tolist(), all_triangles=True)
    default_ppm = float(sheet["px_per_m"]) if sheet.get("px_per_m") is not None else None
    cameras = []
    for v in view_list:
        if v["name"] not in want:
            continue
        x0, y0, w, h = v["rect_px"]
        pic = np.asarray(v["_rgba"], float) if v.get("_rgba") is not None else image[y0:y0 + h, x0:x0 + w]
        if pic.max() > 1.5:
            pic = pic / 255.0
        ppm = float(v.get("px_per_m", default_ppm))
        az = math.radians(v.get("azimuth_deg", v.get("yaw_deg", 0.0)))
        right, away = np.array([math.cos(az), math.sin(az), 0]), np.array([-math.sin(az), math.cos(az), 0])

        def screen(p, v=v, right=right, x0=x0, y0=y0, ppm=ppm):
            return np.stack([v["axis_px"] - x0 + (p @ right) * ppm, v["ground_px"] - y0 - p[..., 2] * ppm], -1)

        pix, tri, bary = _pt_raster(screen(hide.co[hide.tri_verts]), w, h)
        depth = np.full(w * h, 1e9)
        np.minimum.at(depth, pix, (bary * (hide.co[hide.tri_verts[tri]] @ away)).sum(1))
        depth = depth.reshape(h, w)
        line = np.zeros((h, w), bool)
        for ax in (0, 1):
            jump = np.abs(np.diff(depth, axis=ax)) > 0.02
            a, b = [slice(None)] * 2, [slice(None)] * 2
            a[ax], b[ax] = slice(0, -1), slice(1, None)
            line[tuple(a)] |= jump
            line[tuple(b)] |= jump
        paper = pic[..., 3] < 0.5
        if background == "corner":
            paper |= (np.abs(pic[..., :3] - pic[0, 0, :3]) < 2.5 / 255).all(2)
        bad = _pt_dilate(line, edge - 1) | _pt_dilate(paper, edge)
        cameras.append((v["name"], float(want[v["name"]]), screen, away, pic, bad))

    def cast(layer):
        acc, total = np.zeros((len(layer["pix"]), 3)), np.zeros(len(layer["pix"]))
        best, who = np.zeros(len(layer["pix"])), np.full(len(layer["pix"]), -1)
        gnrm = M.tri_nrm[layer["tri"]]
        for c, (_, priority, screen, away, pic, bad) in enumerate(cameras):
            h, w = bad.shape
            facing = -(layer["nrm"] @ away)
            s = screen(layer["pos"]) - 0.5
            i, j = np.floor(s[:, 0]).astype(int), np.floor(s[:, 1]).astype(int)
            ok = (facing > min_facing) & (i >= 0) & (j >= 0) & (i < w - 1) & (j < h - 1)
            idx = np.nonzero(ok)[0]
            i, j = i[idx], j[idx]
            clear = ~(bad[j, i] | bad[j, i + 1] | bad[j + 1, i] | bad[j + 1, i + 1])
            idx, i, j = idx[clear], i[clear], j[clear]
            if occlusion:
                start = layer["pos"][idx] + gnrm[idx] * 3e-4 - away * 3e-4
                back = Vector(-away)
                free = np.fromiter((bvh.ray_cast(p, back)[0] is None for p in start.tolist()), bool, len(idx))
                idx, i, j = idx[free], i[free], j[free]
            fx, fy = (s[idx, 0] - i)[:, None], (s[idx, 1] - j)[:, None]
            col = ((pic[j, i, :3] * (1 - fx) + pic[j, i + 1, :3] * fx) * (1 - fy)
                   + (pic[j + 1, i, :3] * (1 - fx) + pic[j + 1, i + 1, :3] * fx) * fy)
            weight = priority * ((facing[idx] - min_facing) / (1 - min_facing)) ** sharpness + 1e-6
            if feather > 0 and len(idx):
                vis = np.zeros(size * size)
                vis[layer["pix"][idx]] = 1
                near = _pt_box(vis.reshape(size, size), feather)
                of = _pt_box(tex.cover.reshape(size, size).astype(float), feather)
                share = (near / np.maximum(of, 1)).ravel()[layer["pix"][idx]]
                weight *= 0.02 + 0.98 * np.clip(2 * share - 1, 0, 1)
            acc[idx] += col * weight[:, None]
            total[idx] += weight
            top = weight > best[idx]
            best[idx[top]], who[idx[top]] = weight[top], c
        return acc, total, who

    for k, layer in enumerate((tex.main, tex.alt)):
        if not len(layer["pix"]):
            continue
        acc, total, who = cast(layer)
        hit = total > 0
        if k:  # the mirrored side fills only what the left side did not get
            hit &= ~tex.seen[layer["pix"]]
        else:
            winner = who
        tex.rgb[layer["pix"][hit]] = acc[hit] / total[hit, None]
        tex.seen[layer["pix"][hit]] = True
    report = tex.unseen()
    report["views"] = {name: round(100 * float(tex.area[winner == c].sum() / tex.area.sum()), 1)
                       for c, (name, *_) in enumerate(cameras)}
    report["size"] = size
    return tex, report


# ---- flatten and fill ---------------------------------------------------------
def flatten(tex, palette, soft=0.0, shade=(0.55, 1.1), regions=None, obj=None):
    """Takes the drawing's own light and shade out. Each written texel is read
    as one color of `palette` (sRGB, list or {name: rgb}, without shade) times a
    tone in `shade`; the nearest such reading (OKLab) gives the color.
    soft > 0 only pulls a texel to within that OKLab distance of it.
    `regions`/`obj` limit where (one palette per place)."""
    names = list(palette) if isinstance(palette, dict) else list(range(len(palette)))
    colors = np.array([palette[n] for n in names], float) / 255
    sel = tex.texels_of(obj, regions) & tex.seen[tex.main["pix"]]
    pix = tex.main["pix"][sel]
    if not len(pix):
        return {"texels": 0, "colors": {}}
    uniq, back = np.unique(np.rint(tex.rgb[pix] * 255).astype(np.uint8), axis=0, return_inverse=True)
    c = uniq / 255.0
    lab = _pt_oklab(c)
    dist = np.zeros((len(c), len(colors)))
    for k, p in enumerate(colors):
        tone = np.clip(c @ p / max(float(p @ p), 1e-9), shade[0], shade[1])
        dist[:, k] = np.linalg.norm(lab - _pt_oklab(tone[:, None] * p), axis=1) + 0.02 * np.abs(1 - tone)
    pick = np.argmin(dist, 1)
    out = colors[pick]
    if soft > 0:
        d = np.linalg.norm(lab - _pt_oklab(out), axis=1)
        out = out + (c - out) * np.minimum(1, soft / (d + 1e-9))[:, None]
    tex.rgb[pix] = out[back.ravel()]
    area = tex.area[sel]
    share = np.bincount(pick[back.ravel()], area, len(colors)) / area.sum()
    return {"texels": int(len(pix)), "colors": {str(n): round(100 * float(s), 1) for n, s in zip(names, share)}}


def fill_unseen(tex, obj=None, how="region", colors=None):
    """The separate step that gives a color to what no view saw.
    how="region": the region's color in `colors` ({pattern: rgb}), else the
    median of what was seen of the region. how="nearest": the nearest seen
    texel of the same region on the surface. A region with neither is left
    unseen and reported: nothing is made up."""
    if how not in ("region", "nearest"):
        raise ValueError('how is "region" or "nearest"')
    sel = tex.texels_of(obj)
    pix = tex.main["pix"]
    seen = tex.seen[pix].copy()
    filled = 0.0
    used = {}
    edge = tex.seen.reshape(tex.size, tex.size)
    edge = ~(edge[:, :] & np.roll(edge, 1, 0) & np.roll(edge, -1, 0) & np.roll(edge, 1, 1) & np.roll(edge, -1, 1))
    edge = edge.ravel()[pix]  # seen texels beside one that is not
    for name in dict.fromkeys(tex.M.face_region):
        here = sel & (tex.region == name)
        miss, have = here & ~seen, here & seen
        if not miss.any():
            continue
        given = next((c for pat, c in (colors or {}).items() if _pt_is(name, pat)), None)
        if given is None and not have.any():
            continue
        if how == "nearest" and have.any() and given is None:
            src = np.nonzero(have & edge)[0]
            src = src if len(src) else np.nonzero(have)[0]
            kd = KDTree(len(src))
            for k, i in enumerate(src):
                kd.insert(tex.main["pos"][i], k)
            kd.balance()
            near = [src[kd.find(tex.main["pos"][i])[1]] for i in np.nonzero(miss)[0]]
            tex.rgb[pix[miss]] = tex.rgb[pix[near]]
        else:
            color = np.asarray(given, float) / 255 if given is not None else np.median(tex.rgb[pix[have]], 0)
            tex.rgb[pix[miss]] = color
            used[str(name)] = [int(v) for v in np.rint(color * 255)]
        tex.seen[pix[miss]] = True
        filled += float(tex.area[miss].sum())
    report = tex.unseen()
    report.update(filled_pct=round(100 * filled / float(tex.area.sum()), 2), colors=used)
    return report


# ---- paint ----------------------------------------------------------------------
def _pt_loop(tex, obj, loop):
    """A named loop as segments (m, 2, 3) and the regions beside it.
    "lips" or ("border", p): the border of the regions p; ("between", a, b);
    ("open", p): the open edges of p (hems, cuffs); ("points", [...], closed)."""
    if isinstance(loop, str):
        loop = ("border", loop)
    kind, M = loop[0], tex.M
    if kind == "points":
        p = np.asarray(loop[1], float)
        q = np.roll(p, -1, 0)
        n = len(p) if len(loop) > 2 and loop[2] else len(p) - 1
        return np.stack([p[:n], q[:n]], 1), None
    ids = [i for i, o in enumerate(M.objs) if obj is None or o.name in [x.name for x in _pt_list(obj)]]
    a = loop[1]
    b = loop[2] if kind == "between" else None
    segs, beside = [], []
    for (v, w), adj in M.edges.items():
        if M.face_obj[adj[0]] not in ids:
            continue
        inA = [f for f in adj if _pt_is(M.face_region[f], a)]
        rest = [f for f in adj if f not in inA]
        if kind == "open":
            hit = len(adj) == 1 and len(inA) == 1
        elif kind == "border":
            hit = len(inA) == 1
        elif kind == "between":
            hit = len(inA) >= 1 and any(_pt_is(M.face_region[f], b) for f in rest)
        elif kind == "crease":
            deg = float(loop[2]) if len(loop) > 2 else 55.0
            hit = len(adj) == 2 and len(inA) >= 1 and float(np.dot(M.face_nrm[adj[0]], M.face_nrm[adj[1]])) < math.cos(math.radians(deg))
        else:
            raise ValueError(f"no loop kind {kind!r}")
        if hit:
            segs.append((M.co[v], M.co[w]))
            beside += [M.face_region[f] for f in adj]
    if not segs:
        raise ValueError(f"no edge makes the loop {loop!r}")
    return np.array(segs), sorted(set(beside))


def _pt_chain(segs):
    """Order connected segments end-to-end and return (ordered_segs, arc_start, seg_len)."""
    if not len(segs):
        return segs, np.zeros(0), np.zeros(0)
    key = lambda pt: (round(float(pt[0]), 5), round(float(pt[1]), 5), round(float(pt[2]), 5))
    adj = {}
    for i, (a, b) in enumerate(segs):
        adj.setdefault(key(a), []).append((i, 0))
        adj.setdefault(key(b), []).append((i, 1))
    used = [False] * len(segs)
    ordered, starts = [], []
    # Prefer open ends (degree 1) so open paths start at an end.
    ends = sorted(k for k, v in adj.items() if len(v) == 1)
    for start_key in ends + sorted(adj):
        for i, side in adj[start_key]:
            if used[i]:
                continue
            acc = 0.0
            cur_i, cur_side = i, side
            while True:
                used[cur_i] = True
                a, b = segs[cur_i][cur_side], segs[cur_i][1 - cur_side]
                ordered.append((a, b))
                starts.append(acc)
                acc += float(np.linalg.norm(b - a))
                nxt = next(((j, s) for j, s in adj[key(b)] if not used[j]), None)
                if nxt is None:
                    break
                cur_i, cur_side = nxt
    ordered = np.asarray(ordered, float)
    lens = np.linalg.norm(ordered[:, 1] - ordered[:, 0], axis=1)
    return ordered, np.asarray(starts, float), lens


def _pt_near(p, segs, reach, arc=False):
    """Distance of each point to the segments (inf past `reach`), and the point there.
    When `arc=True`, also returns cumulative distance along chained segments."""
    if arc:
        segs, s0, slen = _pt_chain(segs)
    d = np.full(len(p), np.inf)
    at = np.zeros((len(p), 3))
    along = np.zeros(len(p)) if arc else None
    lo, hi = segs.min((0, 1)) - reach, segs.max((0, 1)) + reach
    idx = np.nonzero(((p >= lo) & (p <= hi)).all(1))[0]
    a, ab = segs[:, 0], segs[:, 1] - segs[:, 0]
    l2 = (ab * ab).sum(1) + 1e-20
    step = max(1, 2_000_000 // max(len(segs), 1))
    for s in range(0, len(idx), step):
        i = idx[s:s + step]
        t = np.clip(((p[i][:, None] - a) * ab).sum(2) / l2, 0, 1)
        c = a + ab * t[..., None]
        dist = np.linalg.norm(p[i][:, None] - c, axis=2)
        k = dist.argmin(1)
        rows = np.arange(len(i))
        d[i] = dist[rows, k]
        at[i] = c[rows, k]
        if arc:
            along[i] = s0[k] + t[rows, k] * slen[k]
    return (d, at, along) if arc else (d, at)


def _pt_smooth(x):
    x = np.clip(x, 0, 1)
    return x * x * (3 - 2 * x)


def _pt_hash3(ix, iy, iz, seed):
    """Deterministic lattice hash -> floats in [-1, 1]."""
    h = (ix.astype(np.uint64) * np.uint64(374761393)
         + iy.astype(np.uint64) * np.uint64(668265263)
         + iz.astype(np.uint64) * np.uint64(2147483647)
         + np.uint64(seed * 1274126177))
    h = (h ^ (h >> np.uint64(13))) * np.uint64(1274126177)
    h = (h ^ (h >> np.uint64(16))) & np.uint64(0xFFFFFF)
    return h.astype(np.float64) * (2.0 / 0xFFFFFF) - 1.0


def _pt_noise3(p, seed=1, octaves=1):
    """Seamless 3D smooth value noise in [-1, 1], deterministic."""
    out = np.zeros(len(p), float)
    amp, total, freq = 1.0, 0.0, 1.0
    for o in range(max(1, int(octaves))):
        q = p * freq
        i0 = np.floor(q).astype(np.int64)
        f = q - i0
        u = f * f * (3.0 - 2.0 * f)
        x0, y0, z0 = i0[:, 0], i0[:, 1], i0[:, 2]
        ux, uy, uz = u[:, 0], u[:, 1], u[:, 2]
        s = seed + o * 97
        c000 = _pt_hash3(x0, y0, z0, s)
        c100 = _pt_hash3(x0 + 1, y0, z0, s)
        c010 = _pt_hash3(x0, y0 + 1, z0, s)
        c110 = _pt_hash3(x0 + 1, y0 + 1, z0, s)
        c001 = _pt_hash3(x0, y0, z0 + 1, s)
        c101 = _pt_hash3(x0 + 1, y0, z0 + 1, s)
        c011 = _pt_hash3(x0, y0 + 1, z0 + 1, s)
        c111 = _pt_hash3(x0 + 1, y0 + 1, z0 + 1, s)
        c00 = c000 + (c100 - c000) * ux
        c10 = c010 + (c110 - c010) * ux
        c01 = c001 + (c101 - c001) * ux
        c11 = c011 + (c111 - c011) * ux
        c0 = c00 + (c10 - c00) * uy
        c1 = c01 + (c11 - c01) * uy
        out += amp * (c0 + (c1 - c0) * uz)
        total += amp
        amp *= 0.5
        freq *= 2.03
    return out / total


def paint(tex, obj, ops):
    """Lines, patches, gradients, procedural cloth/leather/hair detail and soft
    shade placed by region and loop, in meters on the surface, so the same ops
    repaint a changed mesh. Each op is a dict; `within` (patterns) limits it
    (default: the regions beside its loop); `opacity` 0..1. Distances are
    straight, not geodesic: limit with `within` where the surface folds back on
    itself.

      {"op": "fill", "within": "lips", "color": rgb}
      {"op": "line", "loop": loop, "width": m, "offset": m, "color": rgb, "dash": m, "gap": m}
      {"op": "patch", "at": (x,y,z), "radius": m or (rx,ry,rz), "color": rgb, "soft": 0..1}
      {"op": "gradient", "within": p, "axis": "x"|"y"|"z"|vector, "stops": [(m, rgb), ...]}
      {"op": "gradient", "loop": loop, "stops": [(distance m, rgb), ...]}
      {"op": "shade", "loop": loop or [loops], "width": m, "strength": 0..1, "below": bool}
          darker near the loops; `below` only under them (a chin, a hem)
      {"op": "grain", "within": p, "scale": m, "strength": 0..1, "octaves": 2, "seed": 1}
          seamless 3D value noise (leather pebble, cloth mottle, subtle skin warmth)
      {"op": "weave", "within": p, "scale": m, "strength": 0..1, "twill": 0.0, "mottle": 0.0, "seed": 1}
          fine crossed warp/weft cloth grain in metric UV space + optional 3D mottle
      {"op": "strands", "within": p, "scale": m, "stretch": 7.0, "strength": 0..1, "center": (x,y,z), "seed": 1}
          directional hair-strand value variation around `center`
      {"op": "slot", "within": p, "slot": 1..4, "base": rgb (else the median)}
          marks `_SLOT` for `ModelParams::palette` and leaves the texture's own
          light and dark there as grays: white is where the palette color shows.

    See `_pt_loop` for loops. Returns, per op, the texels it touched."""
    M, pos, pix = tex.M, tex.main["pos"], tex.main["pix"]
    count = np.bincount(tex.main["tri"], minlength=len(M.tri_face))
    texel = np.sqrt(M.tri_area[tex.main["tri"]] / count[tex.main["tri"]])
    out = []
    for op in ops:
        kind = op["op"]
        within = op.get("within")
        segs = beside = None
        if "loop" in op:
            many = kind == "shade" and isinstance(op["loop"], list)
            found = [_pt_loop(tex, obj, l) for l in (op["loop"] if many else [op["loop"]])]
            segs = np.concatenate([s for s, _ in found])
            beside = sorted({r for _, b in found if b for r in b}) or None
        elif kind == "shade":
            if within is not None:
                segs, beside = _pt_loop(tex, obj, ("border", within))
            else:
                obj_ids = [i for i, o in enumerate(M.objs)
                           if obj is None or o.name in [x.name for x in _pt_list(obj)]]
                edge_segs = [(M.co[v], M.co[w]) for (v, w), adj in M.edges.items()
                             if M.face_obj[adj[0]] in obj_ids
                             and (len(adj) == 1 or M.face_region[adj[0]] != M.face_region[adj[1]])]
                if not edge_segs:
                    raise ValueError("shade without loop found no region border")
                segs = np.array(edge_segs)
        sel = tex.texels_of(obj, within if within is not None else beside)
        idx = np.nonzero(sel)[0]
        p = pos[idx]
        cover = np.zeros(len(idx))
        color = np.asarray(op.get("color", (0, 0, 0)), float) / 255
        color = np.broadcast_to(color, (len(idx), 3))
        if kind == "fill":
            cover[:] = 1
        elif kind == "line":
            off, half = op.get("offset", 0.0), op["width"] / 2
            dash = op.get("dash")
            if dash is not None:
                gap = op.get("gap", dash)
                d, _, along = _pt_near(p, segs, off + half + 0.02, arc=True)
                cover = np.clip((half - np.abs(d - off)) / texel[idx] + 0.5, 0, 1)
                period = float(dash) + float(gap)
                phase = np.mod(along, period)
                edge_t = np.maximum(texel[idx] * 0.6, 1e-5)
                in_dash = _pt_smooth(phase / edge_t) * _pt_smooth((float(dash) - phase) / edge_t)
                cover *= in_dash
            else:
                d, _ = _pt_near(p, segs, off + half + 0.02)
                cover = np.clip((half - np.abs(d - off)) / texel[idx] + 0.5, 0, 1)
        elif kind == "patch":
            r = np.broadcast_to(np.asarray(op["radius"], float), 3)
            d = np.linalg.norm((p - np.asarray(op["at"], float)) / r, axis=1)
            soft = op.get("soft", 0.2)
            cover = _pt_smooth((1 - d) / soft + 0.5) if soft > 0 else (d <= 1).astype(float)
        elif kind == "gradient":
            at = np.array([s[0] for s in op["stops"]], float)
            cols = np.array([s[1] for s in op["stops"]], float) / 255
            if segs is not None:
                v, _ = _pt_near(p, segs, at.max() + 0.02)
                cover = (v <= at.max()).astype(float)
            else:
                axis = op.get("axis", "z")
                axis = {"x": (1, 0, 0), "y": (0, 1, 0), "z": (0, 0, 1)}[axis] if isinstance(axis, str) else axis
                v = p @ _pt_norm(np.asarray(axis, float))
                cover[:] = 1
            v = np.where(np.isfinite(v), v, at.max())
            color = np.stack([np.interp(v, at, cols[:, c]) for c in range(3)], 1)
        elif kind == "shade":
            width = op["width"]
            d, near = _pt_near(p, segs, width)
            cover = _pt_smooth(1 - np.where(np.isfinite(d), d, width) / width)
            if op.get("below"):
                cover *= _pt_smooth((near[:, 2] - p[:, 2]) / (width * 0.25) + 0.5)
            color = tex.rgb[pix[idx]] * (1 - op.get("strength", 0.25))
        elif kind == "grain":
            scale = float(op.get("scale", 0.008))
            stretch = np.broadcast_to(np.asarray(op.get("stretch", 1.0), float), 3)
            n = _pt_noise3(p / (scale * stretch), int(op.get("seed", 1)), int(op.get("octaves", 2)))
            strength = float(op.get("strength", 0.08))
            if "color" in op:
                cover = np.clip(0.5 + 0.5 * n, 0, 1) * strength
            else:
                cover[:] = 1
                color = np.clip(tex.rgb[pix[idx]] * (1.0 + strength * n[:, None]), 0.0, 1.0)
        elif kind == "weave":
            scale = float(op.get("scale", 0.007))
            strength = float(op.get("strength", 0.03))
            twill = float(op.get("twill", 0.5))
            mottle = float(op.get("mottle", 0.025))
            seed = int(op.get("seed", 1))
            u_px = (pix[idx] % tex.size).astype(float)
            v_px = (pix[idx] // tex.size).astype(float)
            step_m = float(np.median(texel[idx])) if len(idx) else scale * 0.25
            u_m, v_m = u_px * step_m, v_px * step_m
            w1 = np.sin(2.0 * math.pi * (u_m + twill * v_m) / scale)
            w2 = np.sin(2.0 * math.pi * (v_m - 0.35 * twill * u_m) / scale)
            pat = 0.55 * w1 + 0.30 * w2 + 0.15 * (w1 * w2)
            if mottle > 0:
                pat = pat * strength + mottle * _pt_noise3(p / (scale * 4.5), seed, 2)
            else:
                pat = pat * strength
            cover[:] = 1
            color = np.clip(tex.rgb[pix[idx]] * (1.0 + pat[:, None]), 0.0, 1.0)
        elif kind == "strands":
            scale = float(op.get("scale", 0.006))
            stretch = float(op.get("stretch", 7.0))
            strength = float(op.get("strength", 0.16))
            seed = int(op.get("seed", 1))
            if "center" in op:
                c = np.asarray(op["center"], float)
                d = p - c
                r = np.linalg.norm(d, axis=1) + 1e-6
                r_xy = np.hypot(d[:, 0], d[:, 1]) + 1e-6
                ang = np.arctan2(d[:, 0], -d[:, 1])
                # Arc around the skull across strands, elevation along strands, radial layer separation.
                q = np.stack([ang * np.maximum(r_xy, 0.04) / scale,
                              d[:, 2] / (scale * stretch),
                              r / (scale * 2.5)], 1)
            else:
                q = np.stack([p[:, 0] / scale, p[:, 1] / scale, p[:, 2] / (scale * stretch)], 1)
            n = 0.65 * _pt_noise3(q, seed, 2) + 0.35 * _pt_noise3(q * [2.1, 1.0, 1.3], seed + 31, 1)
            cover[:] = 1
            color = np.clip(tex.rgb[pix[idx]] * (1.0 + strength * n[:, None]), 0.0, 1.0)
        elif kind == "slot":
            slot = int(op["slot"])
            if not 1 <= slot <= 4:
                raise ValueError("color slots are 1..4")
            have = idx[tex.seen[pix[idx]]]
            base = np.asarray(op["base"], float) / 255 if "base" in op else (
                np.median(tex.rgb[pix[have]], 0) if len(have) else np.ones(3))
            weights = np.array([0.2126, 0.7152, 0.0722])
            tone = np.clip((tex.rgb[pix[idx]] @ weights) / max(float(base @ weights), 1e-3), 0, 1)
            tone = np.where(tex.seen[pix[idx]], tone, 1.0)
            color = np.repeat(tone[:, None], 3, 1)
            cover[:] = 1
            obj_ids = [i for i, o in enumerate(M.objs)
                       if obj is None or o.name in [x.name for x in _pt_list(obj)]]
            pat = within if within is not None else beside
            faces = {f for f in range(len(M.faces))
                     if M.face_obj[f] in obj_ids and (pat is None or _pt_is(M.face_region[f], pat))}
            _pt_set_slot(M, faces, slot)
        else:
            raise ValueError(f"no paint op {kind!r}")
        cover = cover * op.get("opacity", 1.0)
        modulating = kind in ("shade", "grain", "weave", "strands") and "color" not in op
        if modulating:
            hit = (cover > 0) & tex.seen[pix[idx]]
        else:
            hit = cover > 0
        at = pix[idx[hit]]
        # A thin line over a texel nobody wrote does not make its rest seen.
        under = np.where(tex.seen[at][:, None], tex.rgb[at], color[hit])
        tex.rgb[at] = under + (color[hit] - under) * cover[hit][:, None]
        if not modulating and kind != "shade":
            tex.seen[at] |= (cover[hit] >= 0.5) | tex.seen[at]
        entry = {"op": kind, "texels": int(hit.sum())}
        if kind == "slot":
            entry["base"] = [int(v) for v in np.rint(base * 255)]
        out.append(entry)
    return out


def _pt_set_slot(M, faces, slot):
    """`_SLOT` as `color_tools.paint_slots` writes it (INT on FACE)."""
    first = 0
    for oi, o in enumerate(M.objs):
        me = o.data
        n = len(me.polygons)
        att = me.attributes.get("_SLOT")
        if att is not None and (att.domain != 'FACE' or att.data_type != 'INT'):
            me.attributes.remove(att)
            att = None
        if att is None:
            att = me.attributes.new("_SLOT", 'INT', 'FACE')
        v = np.zeros(n, np.int32)
        att.data.foreach_get("value", v)
        mine = [f - first for f in faces if first <= f < first + n]
        v[mine] = slot
        att.data.foreach_set("value", v)
        me.update()
        first += n


# ---- down to vertex colors -------------------------------------------------------
def to_vertex(obj, tex, samples=8, lost=30, share=0.1, name="Col"):
    """The texture averaged into linear vertex colors of the target object(s),
    by nearest point on the surface the texture is on (the same mesh, or
    another: the N64 and 3DS models). Corners of one region share a color, so
    the borders between regions stay sharp. Returns the triangles where more
    than `share` of the surface is farther than `lost` (of 255) from what the
    vertex colors show: model that detail or drop it on purpose."""
    src, dst = tex.M, _PtMesh(obj)
    image = tex.rgba().reshape(-1, 4)
    colors = image[:, :3] / 255.0
    ok = image[:, 3] > 127
    bvh = BVHTree.FromPolygons(src.co.tolist(), src.tri_verts.tolist(), all_triangles=True)
    uv = src.uvs()[src.tri_loops]
    # The centers of a triangle cut in samples^2: a uniform sampling of it.
    n = samples
    bary = [((i + d) / n, (j + d) / n) for d, last in ((1 / 3, n), (2 / 3, n - 1))
            for i in range(last) for j in range(last - i)]
    bary = np.array([(1 - u - v, u, v) for u, v in bary])
    T, S = len(dst.tri_face), len(bary)
    P = np.einsum("sk,tkc->tsc", bary, dst.co[dst.tri_verts]).reshape(-1, 3)
    want = np.repeat(dst.tri_nrm, S, 0)
    hit_tri = np.zeros(len(P), int)
    hit_at = np.zeros((len(P), 3))
    for i, (p, nr) in enumerate(zip(P.tolist(), want.tolist())):
        at, normal, k, d = bvh.find_nearest(p)
        if normal.dot(Vector(nr)) < 0.2:  # the back of something: the nearest face that looks our way
            near = [h for h in bvh.find_nearest_range(p, d + 0.03) if h[1].dot(Vector(nr)) >= 0.2]
            if near:
                at, normal, k, d = min(near, key=lambda h: (h[3], h[2]))
        hit_tri[i], hit_at[i] = k, at
    A, B, C = (src.co[src.tri_verts[hit_tri, c]] for c in range(3))
    e0, e1, e2 = B - A, C - A, hit_at - A
    d00, d01, d11 = (e0 * e0).sum(1), (e0 * e1).sum(1), (e1 * e1).sum(1)
    d20, d21 = (e2 * e0).sum(1), (e2 * e1).sum(1)
    det = d00 * d11 - d01 * d01 + 1e-30
    v, w = (d11 * d20 - d01 * d21) / det, (d00 * d21 - d01 * d20) / det
    sb = np.clip(np.stack([1 - v - w, v, w], 1), 0, 1)
    st = np.einsum("ik,ikc->ic", sb / sb.sum(1)[:, None], uv[hit_tri])
    size = tex.size
    xy = np.stack([st[:, 0] * size, (1 - st[:, 1]) * size], 1) - 0.5
    lo = np.floor(xy).astype(int)
    f = xy - lo
    got, weight = np.zeros((len(P), 3)), np.zeros(len(P))
    for dx, dy in ((0, 0), (1, 0), (0, 1), (1, 1)):
        x, y = np.clip(lo[:, 0] + dx, 0, size - 1), np.clip(lo[:, 1] + dy, 0, size - 1)
        k = y * size + x
        wt = (f[:, 0] if dx else 1 - f[:, 0]) * (f[:, 1] if dy else 1 - f[:, 1]) * ok[k]
        got += colors[k] * wt[:, None]
        weight += wt
    known = weight > 0.25
    got[known] /= weight[known, None]
    linear = _pt_linear(got)
    # One color per vertex and region (the source's where the target has none).
    has_regions = any("trino_regions" in o for o in dst.objs)
    src_face = src.tri_face[hit_tri].reshape(T, S)
    group = []
    for t in range(T):
        f = dst.tri_face[t]
        if has_regions:
            group.append(dst.face_region[f])
        else:
            names = [src.face_region[x] for x in src_face[t]]
            group.append(max(sorted(set(names)), key=names.count))
    ids = {}
    corner = np.array([[ids.setdefault((int(dst.tri_verts[t, c]), group[t]), len(ids)) for c in range(3)] for t in range(T)])
    acc, total = np.zeros((len(ids), 3)), np.zeros(len(ids))
    hat = np.tile(bary, (T, 1)) ** 2 * np.repeat(dst.tri_area, S)[:, None] * known[:, None]
    of = np.repeat(corner, S, 0)
    for c in range(3):
        np.add.at(acc, of[:, c], linear * hat[:, c:c + 1])
        np.add.at(total, of[:, c], hat[:, c])
    bare = total <= 0
    acc[~bare] /= total[~bare, None]
    acc[bare] = _pt_linear(np.asarray(UNSEEN, float) / 255)

    per_loop = np.zeros((len(dst.loop_vert), 4))
    per_loop[:, 3] = 1
    for t in range(T):
        for c in range(3):
            per_loop[dst.tri_loops[t, c], :3] = acc[corner[t, c]]
    for o, (start, count) in zip(dst.objs, dst.loop_start):
        me = o.data
        att = me.color_attributes.get(name)
        if att is not None and (att.domain != 'CORNER' or att.data_type != 'BYTE_COLOR'):
            me.color_attributes.remove(att)
            att = None
        if att is None:
            att = me.color_attributes.new(name=name, type='BYTE_COLOR', domain='CORNER')
        att = me.color_attributes[name]
        att.data.foreach_set("color", per_loop[start:start + count].astype(np.float32).ravel())
        me.color_attributes.active_color = att
        me.color_attributes.render_color_index = me.color_attributes.active_color_index
        me.update()

    # Transfer `_SLOT` onto a target mesh that does not carry its own yet.
    src_has_slot = any(o.data.attributes.get("_SLOT") is not None for o in src.objs)
    dst_has_slot = any(o.data.attributes.get("_SLOT") is not None for o in dst.objs)
    if src_has_slot and not dst_has_slot:
        src_slots = []
        for o in src.objs:
            att = o.data.attributes.get("_SLOT")
            v = np.zeros(len(o.data.polygons), np.int32)
            if att is not None:
                att.data.foreach_get("value", v)
            src_slots.append(v)
        src_slots = np.concatenate(src_slots)
        by_face = {}
        for t in range(T):
            by_face.setdefault(int(dst.tri_face[t]), []).extend(src_slots[src_face[t]].tolist())
        by_slot = {}
        for f, vals in by_face.items():
            s = max(sorted(set(vals)), key=vals.count)
            if s > 0:
                by_slot.setdefault(int(s), set()).add(f)
        for s, fset in by_slot.items():
            _pt_set_slot(dst, fset, s)

    shown = _pt_srgb(np.einsum("sk,tkc->tsc", bary, acc[corner]))
    err = np.abs(shown - got.reshape(T, S, 3)).max(2) * 255
    err = np.where(known.reshape(T, S), err, 0)
    far = (err > lost).mean(1)
    listed = [{"tri": int(t), "object": dst.objs[dst.face_obj[dst.tri_face[t]]].name, "face": int(dst.tri_face[t]),
               "region": group[t], "share": round(float(far[t]), 2), "max_255": int(round(float(err[t].max())))}
              for t in np.nonzero(far > share)[0]]
    listed.sort(key=lambda x: (-x["share"], -x["max_255"], x["tri"]))
    return {"triangles": T, "lost": listed, "lost_count": len(listed), "unpainted_corners": int(bare.sum()),
            "mean_error_255": round(float(err.mean()), 2)}
