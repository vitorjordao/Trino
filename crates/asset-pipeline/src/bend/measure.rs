//! What is measured on one posed mesh: sections across a limb, triangles,
//! seams and borders that open, parts that cross and the lowest point.

use std::collections::HashMap;

use trino_core::{Mat34, Mesh, Vec3};

use super::BendLimits;
use super::skeleton::{Limb, SkelRest, vlen, vnorm};

/// Vertices this close at rest are one point of the surface (m).
const WELD: f32 = 1e-4;
/// Borders this close at rest touch (m).
const TOUCH: f32 = 0.005;
/// Two triangles that share less than this only touch (m).
const GRAZE: f32 = 1e-4;

type Influences = [(usize, f32); 4];

/// An open border: its edges, by vertex.
type Border = Vec<(usize, usize)>;

/// A border vertex and the other border it lies on at rest.
pub(super) struct Touch {
    vertex: usize,
    border: usize,
    rest: f32,
}

/// The mesh at rest and what the measures compare with.
pub(super) struct RestMesh {
    pub positions: Vec<Vec3>,
    pub tris: Vec<[usize; 3]>,
    influences: Vec<Influences>,
    area: Vec<f32>,
    normal: Vec<Vec3>,
    min_angle: Vec<f32>,
    /// The first vertex at each vertex's place: the surface's own topology,
    /// without the copies normals, colors and materials ask for.
    pub weld: Vec<usize>,
    /// Which connected piece each triangle is of, out of `islands`.
    pub island: Vec<usize>,
    pub islands: usize,
    /// Vertices at one place that follow different joints.
    seams: Vec<(usize, usize)>,
    borders: Vec<Border>,
    touches: Vec<Touch>,
}

impl RestMesh {
    pub fn of(mesh: &Mesh) -> RestMesh {
        let positions: Vec<Vec3> = (0..mesh.vertex_count).map(|i| mesh.position(i)).collect();
        let influences: Vec<Influences> =
            (0..mesh.vertex_count).map(|i| mesh.influences(i)).collect();
        let tris: Vec<[usize; 3]> = (0..mesh.index_count / 3)
            .map(|t| [0, 1, 2].map(|k| mesh.index(t * 3 + k) as usize))
            .collect();
        let corners = |t: &[usize; 3]| t.map(|v| positions[v]);
        let cross = |t: &[usize; 3]| {
            let [a, b, c] = corners(t);
            (b - a).cross(c - a)
        };
        let weld = weld(&positions);
        let mut piece: Vec<usize> = (0..positions.len()).collect();
        for t in &tris {
            join(&mut piece, weld[t[0]], weld[t[1]]);
            join(&mut piece, weld[t[1]], weld[t[2]]);
        }
        let mut ids = HashMap::new();
        let island = tris
            .iter()
            .map(|t| {
                let n = ids.len();
                *ids.entry(root(&mut piece, weld[t[0]])).or_insert(n)
            })
            .collect();
        let seams = (0..positions.len())
            .filter(|&v| weld[v] != v && !same_influences(&influences[weld[v]], &influences[v]))
            .map(|v| (weld[v], v))
            .collect();
        let borders = open_borders(&tris, &weld);
        let mut touches = Vec::new();
        for (from, b) in borders.iter().enumerate() {
            for (to, other) in borders.iter().enumerate().filter(|o| o.0 != from) {
                touches.extend(touching(b, to, other, &positions, TOUCH));
            }
        }
        RestMesh {
            area: tris.iter().map(|t| vlen(cross(t)) * 0.5).collect(),
            normal: tris
                .iter()
                .map(|t| vnorm(cross(t)).unwrap_or(Vec3::ZERO))
                .collect(),
            min_angle: tris.iter().map(|t| min_angle_deg(corners(t))).collect(),
            islands: ids.len(),
            positions,
            influences,
            tris,
            weld,
            island,
            seams,
            borders,
            touches,
        }
    }

    /// How much of vertex `v` joint `j` moves.
    pub fn weight(&self, v: usize, j: usize) -> f32 {
        weight_of(&self.influences[v], j)
    }

    /// The vertices any of the joints marked in `on` moves.
    pub fn moved_by(&self, on: &[bool]) -> Vec<bool> {
        self.influences
            .iter()
            .map(|i| i.iter().any(|&(j, w)| w > 0.0 && on.get(j) == Some(&true)))
            .collect()
    }

    pub fn lowest(&self) -> f32 {
        lowest(&self.positions)
    }
}

fn lowest(p: &[Vec3]) -> f32 {
    p.iter().fold(f32::MAX, |lo, p| lo.min(p.y))
}

fn weight_of(i: &Influences, j: usize) -> f32 {
    i.iter().filter(|x| x.0 == j).map(|x| x.1).sum()
}

/// The same joints with the same weights, to within the bake's byte steps.
fn same_influences(a: &Influences, b: &Influences) -> bool {
    let near = |x: &Influences, y: &Influences| {
        x.iter()
            .all(|&(j, _)| (weight_of(x, j) - weight_of(y, j)).abs() < 0.012)
    };
    near(a, b) && near(b, a)
}

fn root(of: &mut [usize], mut i: usize) -> usize {
    while of[i] != i {
        of[i] = of[of[i]];
        i = of[i];
    }
    i
}

fn join(of: &mut [usize], a: usize, b: usize) {
    let (a, b) = (root(of, a), root(of, b));
    of[a.max(b)] = a.min(b);
}

fn weld(p: &[Vec3]) -> Vec<usize> {
    let cell = |v: f32| (v / (WELD * 2.0)).floor() as i64;
    let mut grid: HashMap<(i64, i64, i64), Vec<usize>> = HashMap::new();
    let mut out = Vec::with_capacity(p.len());
    for (i, &v) in p.iter().enumerate() {
        let c = (cell(v.x), cell(v.y), cell(v.z));
        let around = (0..27).map(|k| (c.0 + k % 3 - 1, c.1 + k / 3 % 3 - 1, c.2 + k / 9 - 1));
        let first = around
            .filter_map(|c| grid.get(&c))
            .flatten()
            .copied()
            .filter(|&o| vlen(p[o] - v) <= WELD)
            .min();
        out.push(first.unwrap_or(i));
        if first.is_none() {
            grid.entry(c).or_default().push(i);
        }
    }
    out
}

/// The edges only one triangle has, joined into borders. In vertex order, so
/// that a report never depends on a hash.
fn open_borders(tris: &[[usize; 3]], weld: &[usize]) -> Vec<Border> {
    let mut seen: HashMap<(usize, usize), (usize, usize, usize)> = HashMap::new();
    for t in tris {
        for k in 0..3 {
            let (u, v) = (t[k], t[(k + 1) % 3]);
            let (a, b) = (weld[u], weld[v]);
            if a != b {
                seen.entry((a.min(b), a.max(b))).or_insert((0, u, v)).0 += 1;
            }
        }
    }
    let mut open: Vec<((usize, usize), (usize, usize))> = seen
        .into_iter()
        .filter(|(_, (n, _, _))| *n == 1)
        .map(|(k, (_, u, v))| (k, (u, v)))
        .collect();
    open.sort_unstable();
    let mut of: Vec<usize> = (0..weld.len()).collect();
    for ((a, b), _) in &open {
        join(&mut of, *a, *b);
    }
    let mut slot = HashMap::new();
    let mut out: Vec<Border> = Vec::new();
    for ((a, _), edge) in open {
        let s = *slot.entry(root(&mut of, a)).or_insert_with(|| {
            out.push(Vec::new());
            out.len() - 1
        });
        out[s].push(edge);
    }
    out
}

fn to_segment(p: Vec3, a: Vec3, b: Vec3) -> f32 {
    let ab = b - a;
    let t = ((p - a).dot(ab) / ab.dot(ab).max(1e-12)).clamp(0.0, 1.0);
    vlen(p - (a + ab * t))
}

fn to_border(p: Vec3, border: &Border, pos: &[Vec3]) -> f32 {
    border
        .iter()
        .map(|&(a, b)| to_segment(p, pos[a], pos[b]))
        .fold(f32::MAX, f32::min)
}

fn touching(from: &Border, to: usize, other: &Border, pos: &[Vec3], reach: f32) -> Vec<Touch> {
    let mut verts: Vec<usize> = from.iter().flat_map(|e| [e.0, e.1]).collect();
    verts.sort_unstable();
    verts.dedup();
    verts
        .into_iter()
        .filter_map(|vertex| {
            let rest = to_border(pos[vertex], other, pos);
            (rest <= reach).then_some(Touch {
                vertex,
                border: to,
                rest,
            })
        })
        .collect()
}

fn min_angle_deg([a, b, c]: [Vec3; 3]) -> f32 {
    let (Some(ab), Some(bc), Some(ca)) = (vnorm(b - a), vnorm(c - b), vnorm(a - c)) else {
        return 0.0;
    };
    let sharpest = (-ab.dot(ca)).max(-bc.dot(ab)).max(-ca.dot(bc));
    sharpest.clamp(-1.0, 1.0).acos().to_degrees()
}

// ---------------------------------------------------------------------------
// Sections
// ---------------------------------------------------------------------------

/// One closed cut across a limb at rest: a loop of points on the mesh's edges.
/// A pose carries them along, and the loop it leaves is the same cut bent.
pub(super) struct Cut {
    /// Between two vertices, how far from the first to the second.
    points: Vec<(usize, usize, f32)>,
    /// Which points each triangle joins, in the triangle's own direction.
    edges: Vec<(usize, usize)>,
    /// How far its middle is from the bone.
    off: f32,
}

impl Cut {
    /// The cuts of the triangles `of` by the plane through `at` with normal
    /// `n`: the closed loop nearest to `at`.
    pub fn of(rest: &RestMesh, of: &[usize], at: Vec3, n: Vec3) -> Option<Cut> {
        let pos = &rest.positions;
        let mut ids: HashMap<(usize, usize), usize> = HashMap::new();
        let mut points: Vec<(usize, usize, f32)> = Vec::new();
        let mut edges: Vec<(usize, usize)> = Vec::new();
        for &t in of {
            let tri = rest.tris[t];
            let d = tri.map(|v| (pos[v] - at).dot(n));
            let mut hit = [None; 2];
            for k in 0..3 {
                let l = (k + 1) % 3;
                if (d[k] >= 0.0) == (d[l] >= 0.0) {
                    continue;
                }
                let (a, b) = (rest.weld[tri[k]], rest.weld[tri[l]]);
                let id = *ids.entry((a.min(b), a.max(b))).or_insert_with(|| {
                    points.push((tri[k], tri[l], d[k] / (d[k] - d[l])));
                    points.len() - 1
                });
                // Down through the plane first, then up: every triangle of a
                // surface says it the same way around.
                hit[(d[l] >= 0.0) as usize] = Some(id);
            }
            if let [Some(a), Some(b)] = hit {
                edges.push((a, b));
            }
        }
        let mut of_loop: Vec<usize> = (0..points.len()).collect();
        let mut ends = vec![0u32; points.len()];
        for &(a, b) in &edges {
            join(&mut of_loop, a, b);
            ends[a] += 1;
            ends[b] += 1;
        }
        let roots: Vec<usize> = (0..points.len()).map(|i| root(&mut of_loop, i)).collect();
        let mut loops: Vec<usize> = roots.clone();
        loops.sort_unstable();
        loops.dedup();
        loops
            .into_iter()
            .filter_map(|r| {
                let own: Vec<usize> = (0..points.len()).filter(|&i| roots[i] == r).collect();
                // An open cut runs off the piece looked at: no limb there.
                if own.len() < 3 || own.iter().any(|&i| ends[i] % 2 != 0) {
                    return None;
                }
                let new = |i: usize| own.binary_search(&i).expect("both ends are of one loop");
                let mut cut = Cut {
                    points: own.iter().map(|&i| points[i]).collect(),
                    edges: (edges.iter().filter(|e| roots[e.0] == r))
                        .map(|e| (new(e.0), new(e.1)))
                        .collect(),
                    off: 0.0,
                };
                let p = cut.placed(pos);
                cut.off = vlen(middle(&p) - at);
                Some(cut)
            })
            .min_by(|a, b| a.off.total_cmp(&b.off))
    }

    fn placed(&self, pos: &[Vec3]) -> Vec<Vec3> {
        let at = |&(a, b, t): &(usize, usize, f32)| pos[a] + (pos[b] - pos[a]) * t;
        self.points.iter().map(at).collect()
    }

    /// The area the loop encloses in the pose `pos`, and the narrowest it is
    /// between two parallel lines.
    pub fn size(&self, pos: &[Vec3]) -> (f32, f32) {
        let p = self.placed(pos);
        let o = middle(&p);
        let sum = (self.edges.iter()).fold(Vec3::ZERO, |s, &(a, b)| s + (p[a] - o).cross(p[b] - o));
        // Turned to nothing, like a candy's wrapper.
        let Some(n) = vnorm(sum) else {
            return (0.0, 0.0);
        };
        let across = match n.x.abs() < 0.9 {
            true => Vec3::new(1.0, 0.0, 0.0),
            false => Vec3::new(0.0, 1.0, 0.0),
        };
        let e1 = vnorm(n.cross(across)).expect("n is not along it");
        let e2 = n.cross(e1);
        let flat = p.iter().map(|&q| [(q - o).dot(e1), (q - o).dot(e2)]);
        (vlen(sum) * 0.5, narrowest(&hull(flat.collect())))
    }
}

fn middle(p: &[Vec3]) -> Vec3 {
    p.iter().fold(Vec3::ZERO, |s, &q| s + q) * (1.0 / p.len().max(1) as f32)
}

fn turn(o: [f32; 2], a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - o[0]) * (b[1] - o[1]) - (a[1] - o[1]) * (b[0] - o[0])
}

fn hull(mut p: Vec<[f32; 2]>) -> Vec<[f32; 2]> {
    p.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    p.dedup();
    if p.len() < 3 {
        return p;
    }
    let half = |points: &mut dyn Iterator<Item = [f32; 2]>| {
        let mut h: Vec<[f32; 2]> = Vec::new();
        for q in points {
            while h.len() >= 2 && turn(h[h.len() - 2], h[h.len() - 1], q) <= 0.0 {
                h.pop();
            }
            h.push(q);
        }
        h.pop();
        h
    };
    let mut h = half(&mut p.iter().copied());
    h.extend(half(&mut p.iter().rev().copied()));
    h
}

/// The narrowest width of a convex outline: always across one of its edges.
fn narrowest(h: &[[f32; 2]]) -> f32 {
    let mut width = f32::MAX;
    for i in 0..h.len() {
        let (a, b) = (h[i], h[(i + 1) % h.len()]);
        let len = (b[0] - a[0]).hypot(b[1] - a[1]);
        if len > 1e-7 {
            let far = h.iter().map(|&q| turn(a, b, q)).fold(0.0, f32::max);
            width = width.min(far / len);
        }
    }
    if h.len() < 3 { 0.0 } else { width }
}

// ---------------------------------------------------------------------------
// Parts
// ---------------------------------------------------------------------------

/// Some of the mesh by name: a submesh's glTF material (or `#index`), a
/// joint, or a glob of either (`*Leg`). Submeshes are looked for first.
pub(super) struct Part {
    pub name: String,
    pub verts: Vec<usize>,
    tris: Vec<usize>,
    borders: Vec<Border>,
}

impl Part {
    pub fn find(
        name: &str,
        mesh: &Mesh,
        rest: &RestMesh,
        joints: &[String],
        submeshes: &[String],
    ) -> Result<Part, String> {
        let mut take = vec![false; rest.tris.len()];
        for i in 0..mesh.submesh_count() {
            let named = submeshes.get(i).is_some_and(|n| glob(name, n));
            if let Some(s) = mesh.submesh(i).filter(|_| named || name == format!("#{i}")) {
                let first = s.first_index as usize / 3;
                take[first..first + s.index_count as usize / 3].fill(true);
            }
        }
        if !take.contains(&true) {
            let on: Vec<bool> = joints.iter().map(|j| glob(name, j)).collect();
            for (t, tri) in rest.tris.iter().enumerate() {
                let own = |v: &&usize| on.get(mesh.joint_of_vertex(**v)) == Some(&true);
                take[t] = tri.iter().filter(own).count() >= 2;
            }
        }
        let tris: Vec<usize> = (0..take.len()).filter(|&t| take[t]).collect();
        if tris.is_empty() {
            return Err(format!(
                "`{name}` is no submesh or joint with triangles here"
            ));
        }
        let own: Vec<[usize; 3]> = tris.iter().map(|&t| rest.tris[t]).collect();
        let mut verts: Vec<usize> = own.iter().flatten().copied().collect();
        verts.sort_unstable();
        verts.dedup();
        Ok(Part {
            name: name.to_string(),
            borders: open_borders(&own, &rest.weld),
            verts,
            tris,
        })
    }

    /// Is `p` inside? By how much of the view from it the surface fills, so
    /// that an open sleeve or a leg cut from its body has an inside too.
    fn holds(&self, p: Vec3, rest: &RestMesh, pos: &[Vec3]) -> bool {
        let mut angle = 0.0f32;
        for &t in &self.tris {
            let [a, b, c] = rest.tris[t].map(|v| pos[v] - p);
            let (la, lb, lc) = (vlen(a), vlen(b), vlen(c));
            let across = a.dot(b.cross(c));
            let along = la * lb * lc + a.dot(b) * lc + b.dot(c) * la + c.dot(a) * lb;
            angle += across.atan2(along);
        }
        // Half the solid angle was summed: a whole sphere is 2 pi.
        angle.abs() > std::f32::consts::PI
    }
}

fn glob(pattern: &str, text: &str) -> bool {
    fn go(p: &[u8], t: &[u8]) -> bool {
        match (p.first(), t.first()) {
            (None, None) => true,
            (Some(b'*'), _) => go(&p[1..], t) || (!t.is_empty() && go(p, &t[1..])),
            (Some(b'?'), Some(_)) => go(&p[1..], &t[1..]),
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b) && go(&p[1..], &t[1..]),
            _ => false,
        }
    }
    go(pattern.as_bytes(), text.as_bytes())
}

/// Two parts that must not cross, and what of the first is inside the second
/// by design (a foot in its boot).
pub(super) struct Pair {
    pub a: Part,
    pub b: Part,
    tucked: Vec<bool>,
    /// How deep they already cross as modelled.
    pub at_rest: f32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Crossing {
    pub depth: f32,
    pub tris: usize,
}

type Bounds = (Vec3, Vec3);

fn bounds(p: impl Iterator<Item = Vec3>) -> Bounds {
    let (lo, hi) = (f32::MAX, f32::MIN);
    p.fold(
        (Vec3::new(lo, lo, lo), Vec3::new(hi, hi, hi)),
        |(l, h), p| {
            (
                Vec3::new(l.x.min(p.x), l.y.min(p.y), l.z.min(p.z)),
                Vec3::new(h.x.max(p.x), h.y.max(p.y), h.z.max(p.z)),
            )
        },
    )
}

fn meet(a: &Bounds, b: &Bounds) -> bool {
    let axis = |al: f32, ah: f32, bl: f32, bh: f32| al <= bh && bl <= ah;
    axis(a.0.x, a.1.x, b.0.x, b.1.x)
        && axis(a.0.y, a.1.y, b.0.y, b.1.y)
        && axis(a.0.z, a.1.z, b.0.z, b.1.z)
}

impl Pair {
    pub fn new(a: Part, b: Part, rest: &RestMesh) -> Pair {
        let mut pair = Pair {
            tucked: vec![false; a.verts.len()],
            a,
            b,
            at_rest: 0.0,
        };
        pair.tucked = pair
            .a
            .verts
            .iter()
            .map(|&v| pair.b.holds(rest.positions[v], rest, &rest.positions))
            .collect();
        pair.at_rest = pair.check(rest, &rest.positions, None).depth;
        pair
    }

    /// How deep the first goes into the second in the pose `pos`, and how many
    /// of its triangles cross; `bad` marks them.
    pub fn check(&self, rest: &RestMesh, pos: &[Vec3], mut bad: Option<&mut [bool]>) -> Crossing {
        let box_a = bounds(self.a.verts.iter().map(|&v| pos[v]));
        let box_b = bounds(self.b.verts.iter().map(|&v| pos[v]));
        let mut out = Crossing::default();
        if !meet(&box_a, &box_b) {
            return out;
        }
        let near = |tris: &[usize], other: &Bounds| -> Vec<(usize, Bounds)> {
            tris.iter()
                .map(|&t| (t, bounds(rest.tris[t].iter().map(|&v| pos[v]))))
                .filter(|(_, b)| meet(b, other))
                .collect()
        };
        let of_b = near(&self.b.tris, &box_a);
        for (ta, ba) in near(&self.a.tris, &box_b) {
            let a = rest.tris[ta];
            let mut crossed = false;
            for (tb, _) in of_b.iter().filter(|(_, bb)| meet(&ba, bb)) {
                let b = rest.tris[*tb];
                // Neighbors share an edge or a corner: that is no crossing.
                if a.iter()
                    .any(|&u| b.iter().any(|&v| rest.weld[u] == rest.weld[v]))
                {
                    continue;
                }
                if let Some(d) = crossing(a.map(|v| pos[v]), b.map(|v| pos[v])) {
                    out.depth = out.depth.max(d);
                    crossed = true;
                }
            }
            if crossed {
                out.tris += 1;
                if let Some(bad) = &mut bad {
                    bad[ta] = true;
                }
            }
        }
        for (&v, _) in self.a.verts.iter().zip(&self.tucked).filter(|(_, t)| !**t) {
            let p = pos[v];
            if meet(&(p, p), &box_b) && self.b.holds(p, rest, pos) {
                let d = (self.b.tris.iter())
                    .map(|&t| to_triangle(p, rest.tris[t].map(|v| pos[v])))
                    .fold(f32::MAX, f32::min);
                out.depth = out.depth.max(d);
            }
        }
        out
    }
}

/// How far `p` is from the triangle.
fn to_triangle(p: Vec3, [a, b, c]: [Vec3; 3]) -> f32 {
    let n = (b - a).cross(c - a);
    let within = [(a, b), (b, c), (c, a)]
        .iter()
        .all(|&(u, v)| n.cross(v - u).dot(p - u) >= 0.0);
    match vnorm(n).filter(|_| within) {
        Some(n) => (p - a).dot(n).abs(),
        None => to_segment(p, a, b)
            .min(to_segment(p, b, c))
            .min(to_segment(p, c, a)),
    }
}

/// How far two triangles go through each other: the least either would have to
/// move along the other's normal. `None` when they are apart or only touch.
fn crossing(a: [Vec3; 3], b: [Vec3; 3]) -> Option<f32> {
    let na = vnorm((a[1] - a[0]).cross(a[2] - a[0]))?;
    let nb = vnorm((b[1] - b[0]).cross(b[2] - b[0]))?;
    let sides = |t: &[Vec3; 3], o: Vec3, n: Vec3| t.map(|p| (p - o).dot(n));
    let through = |d: &[f32; 3]| {
        let far = |s: f32| d.iter().map(|&x| x * s).fold(0.0, f32::max);
        far(1.0).min(far(-1.0))
    };
    let (da, db) = (sides(&a, b[0], nb), sides(&b, a[0], na));
    let depth = through(&da).min(through(&db));
    if depth <= GRAZE {
        return None;
    }
    // Both cross the line the planes share: do they on the same stretch?
    let line = vnorm(na.cross(nb))?;
    let stretch = |t: &[Vec3; 3], d: &[f32; 3]| {
        let mut s = (f32::MAX, f32::MIN);
        for k in 0..3 {
            let l = (k + 1) % 3;
            if (d[k] >= 0.0) != (d[l] >= 0.0) {
                let x = (t[k] + (t[l] - t[k]) * (d[k] / (d[k] - d[l]))).dot(line);
                s = (s.0.min(x), s.1.max(x));
            }
        }
        s
    };
    let (sa, sb) = (stretch(&a, &da), stretch(&b, &db));
    (sa.1.min(sb.1) - sa.0.max(sb.0) > GRAZE).then_some(depth)
}

// ---------------------------------------------------------------------------
// One pose
// ---------------------------------------------------------------------------

/// Everything the poses are judged against.
pub(super) struct Subject<'a> {
    pub rest: RestMesh,
    pub skel: SkelRest,
    pub limbs: Vec<Limb>,
    pub pairs: Vec<Pair>,
    /// Borders named in the manifest as touching, beside the found ones.
    pub named: Vec<(Vec<Touch>, Vec<Border>)>,
    pub limits: &'a BendLimits,
}

/// The narrowest cut at one joint.
#[derive(Clone, Copy, Debug)]
pub(super) struct Thinnest {
    /// Which of the joints that turned.
    pub joint: usize,
    pub width: f32,
    pub area: f32,
    /// The mean of the cuts' areas: how much of the limb is left around it.
    pub kept: f32,
}

#[derive(Default)]
pub(super) struct Measures {
    pub flipped: usize,
    pub bad_area: usize,
    pub bad_angle: usize,
    pub thin: Option<Thinnest>,
    pub seam: f32,
    pub border: f32,
    pub lowest: f32,
    pub crossings: Vec<Crossing>,
}

/// What a picture of the pose needs.
pub(super) struct Picture {
    pub positions: Vec<Vec3>,
    pub bad: Vec<bool>,
}

impl Measures {
    pub fn tear(&self) -> f32 {
        self.seam.max(self.border)
    }

    pub fn depth(&self) -> f32 {
        self.crossings.iter().map(|c| c.depth).fold(0.0, f32::max)
    }
}

impl Subject<'_> {
    /// The borders of two named parts that touch at rest.
    pub fn name_borders(rest: &RestMesh, a: &Part, b: &Part) -> (Vec<Touch>, Vec<Border>) {
        let mut touches = Vec::new();
        for from in &a.borders {
            for (to, other) in b.borders.iter().enumerate() {
                touches.extend(touching(from, to, other, &rest.positions, TOUCH * 2.0));
            }
        }
        (touches, b.borders.clone())
    }

    /// Measure the pose `skin`. `turned` are the joints a
    /// range of motion bends; `moving` leaves out the
    /// triangles nothing moved.
    pub fn measure(
        &self,
        mesh: &Mesh,
        skin: &[Mat34],
        turned: &[usize],
        moving: Option<&[bool]>,
        picture: bool,
    ) -> (Measures, Option<Picture>) {
        let rest = &self.rest;
        let count = self.skel.world.len();
        // The engine's own skinning, not a copy of it.
        let pos: Vec<Vec3> = (0..mesh.vertex_count)
            .map(|v| mesh.posed_position(v, skin, count))
            .collect();
        let mut bad = vec![false; if picture { rest.tris.len() } else { 0 }];
        let mut m = Measures {
            lowest: lowest(&pos),
            ..Measures::default()
        };
        let sharp = self.limits.min_tri_angle_deg.to_radians().cos();
        for (t, tri) in rest.tris.iter().enumerate() {
            if rest.area[t] < 1e-10 || moving.is_some_and(|m| !tri.iter().any(|&v| m[v])) {
                continue;
            }
            let [a, b, c] = tri.map(|v| pos[v]);
            let (ab, bc, ca) = (b - a, c - b, a - c);
            let n = ab.cross(c - a);
            // Where the joints would turn the triangle's normal to.
            let turned = tri.iter().fold(Vec3::ZERO, |s, &v| {
                let of = rest.influences[v].iter().filter(|i| i.1 > 0.0);
                of.fold(s, |s, &(j, w)| {
                    s + skin[j].transform_dir(rest.normal[t]) * w
                })
            });
            let ratio = vlen(n) * 0.5 / rest.area[t];
            let flipped = n.dot(turned) <= 0.0;
            let area =
                ratio < self.limits.min_tri_area_ratio || ratio > self.limits.max_tri_area_ratio;
            let (la, lb, lc) = (vlen(ab), vlen(bc), vlen(ca));
            let cosine = (-ab.dot(ca) / (la * lc))
                .max(-bc.dot(ab) / (lb * la))
                .max(-ca.dot(bc) / (lc * lb));
            // A sliver as modelled is no fault of the pose.
            let angle =
                cosine > sharp && cosine.min(1.0).acos().to_degrees() < rest.min_angle[t] - 0.5;
            m.flipped += flipped as usize;
            m.bad_area += area as usize;
            m.bad_angle += angle as usize;
            if picture {
                bad[t] = flipped || area || angle;
            }
        }

        for &j in turned {
            let limb = &self.limbs[j];
            let (mut width, mut area, mut kept) = (f32::MAX, f32::MAX, 0.0);
            for s in &limb.sections {
                let (a, w) = s.cut.size(&pos);
                width = width.min(w / s.width);
                area = area.min(a / s.area);
                kept += (a / s.area).min(1.0);
            }
            if limb.sections.is_empty() {
                continue;
            }
            let here = Thinnest {
                joint: j,
                width,
                area,
                kept: kept / limb.sections.len() as f32,
            };
            if m.thin
                .is_none_or(|t| here.width.min(here.area) < t.width.min(t.area))
            {
                m.thin = Some(here);
            }
        }

        let mut torn = vec![false; if picture { pos.len() } else { 0 }];
        for &(u, v) in &rest.seams {
            let gap = vlen(pos[u] - pos[v]);
            m.seam = m.seam.max(gap);
            if picture && gap > self.limits.max_tear {
                (torn[u], torn[v]) = (true, true);
            }
        }
        let named = self.named.iter().map(|(t, b)| (t, b));
        for (touches, borders) in named.chain([(&rest.touches, &rest.borders)]) {
            for t in touches {
                let gap = to_border(pos[t.vertex], &borders[t.border], &pos) - t.rest;
                m.border = m.border.max(gap);
                if picture && gap > self.limits.max_tear {
                    torn[t.vertex] = true;
                }
            }
        }
        for pair in &self.pairs {
            let marks = picture.then_some(&mut bad[..]);
            m.crossings.push(pair.check(rest, &pos, marks));
        }
        let picture = picture.then(|| {
            for (t, tri) in rest.tris.iter().enumerate() {
                bad[t] |= tri.iter().any(|&v| torn[v]);
            }
            Picture {
                positions: pos,
                bad,
            }
        });
        (m, picture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_matches_by_glob_whatever_its_case() {
        assert!(glob("*Leg", "leftUpperLeg"));
        assert!(glob("left?pper*", "leftUpperLeg"));
        assert!(glob("coat", "Coat"));
        assert!(!glob("*Leg", "leftLegs"));
        assert!(!glob("arm", "leftArm"));
    }

    #[test]
    fn two_triangles_cross_by_the_least_way_out_and_touching_is_not_crossing() {
        let v = Vec3::new;
        let floor = [v(-1.0, 0.0, -1.0), v(-1.0, 0.0, 3.0), v(3.0, 0.0, -1.0)];
        let blade = |y: f32| [v(0.0, y, 0.0), v(0.1, y + 1.0, 0.0), v(-0.1, y + 1.0, 0.0)];
        let d = crossing(blade(-0.02), floor).unwrap();
        assert!((d - 0.02).abs() < 1e-5, "{d}");
        assert!(crossing(blade(0.0), floor).is_none(), "a corner on it");
        assert!(crossing(blade(0.1), floor).is_none(), "above it");
        let aside = blade(-0.02).map(|p| p + v(5.0, 0.0, 0.0));
        assert!(crossing(aside, floor).is_none(), "beside it");
    }

    #[test]
    fn the_narrowest_width_of_a_box_is_its_short_side() {
        let h = hull(vec![
            [0.0, 0.0],
            [2.0, 0.0],
            [2.0, 0.5],
            [0.0, 0.5],
            [1.0, 0.2],
        ]);
        assert_eq!(h.len(), 4);
        assert!((narrowest(&h) - 0.5).abs() < 1e-6);
    }
}
