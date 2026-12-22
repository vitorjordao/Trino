//! Ribbons (`trino_core::ribbon`): lines, trails and ropes written as dynamic
//! meshes. Expected positions are worked out by hand from the construction:
//! a segment's side is `face x direction`, a vertex pair sits at `point +- side
//! * half width`, a miter runs along the sum of the two sides, a cap is a
//! quarter circle. Every mesh a test writes also has to pass
//! `DynamicMesh::check` and face the way its normals say.

use trino_core::ribbon::Strand;
use trino_core::{
    Alignment, Along, AlphaKey, Caps, Color, ColorKey, Curve, CurveKey, DynVertex, DynamicMesh,
    Gradient, GradientMode, RibbonError, RibbonStyle, RibbonWriter, Rope, RopeConfig, Trail,
    TrailConfig, UvMode, Vec3, Wrap,
};

const BLANK: DynVertex = DynVertex::new(Vec3::ZERO, Vec3::ZERO, Color::WHITE);

fn v3(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

fn near(a: Vec3, b: Vec3, tol: f32, what: &str) {
    let d = a - b;
    assert!(d.dot(d).sqrt() <= tol, "{what}: {a:?} vs {b:?}");
}

fn close(a: f32, b: f32, tol: f32, what: &str) {
    assert!((a - b).abs() <= tol, "{what}: {a} vs {b}");
}

/// Facing a camera looking along +Z: the face normal is -Z.
fn facing_z() -> Alignment {
    Alignment::ViewDirection {
        forward: v3(0.0, 0.0, 1.0),
    }
}

struct Out {
    vertices: Vec<DynVertex>,
    indices: Vec<u16>,
}

impl Out {
    fn pos(&self, i: usize) -> Vec3 {
        self.vertices[i].position
    }
}

fn write(points: &[Vec3], style: &RibbonStyle) -> Out {
    write_with(points, style, true)
}

/// `facing: false` skips the front-face check: a corner sharper than the
/// miter limit folds its quad over, by design (round it with
/// `corner_vertices`).
fn write_with(points: &[Vec3], style: &RibbonStyle, facing: bool) -> Out {
    let mut v = vec![BLANK; 4096];
    let mut i = vec![0u16; 6 * 4096];
    let mut w = RibbonWriter::new(&mut v, &mut i);
    w.line(points, style).unwrap();
    let (nv, ni) = w.counts();
    if facing {
        check(&w.mesh());
    } else {
        w.mesh().check(65_536).unwrap();
    }
    v.truncate(nv);
    i.truncate(ni);
    Out {
        vertices: v,
        indices: i,
    }
}

/// The mesh is valid, and no triangle faces against its vertex normals.
fn check(mesh: &DynamicMesh) {
    mesh.check(65_536).unwrap();
    for t in mesh.indices.chunks(3) {
        let [a, b, c] = [t[0], t[1], t[2]].map(|k| mesh.vertices[k as usize]);
        let n = (b.position - a.position).cross(c.position - a.position);
        let facing = n.dot(a.normal + b.normal + c.normal);
        let area = n.dot(n).sqrt();
        assert!(
            facing >= -1e-4 * (1.0 + area),
            "a triangle faces away from its normals: {a:?} {b:?} {c:?}"
        );
    }
}

fn flat() -> RibbonStyle<'static> {
    RibbonStyle::new(facing_z())
}

const LINE: [Vec3; 2] = [Vec3::new(0.0, 0.0, 0.0), Vec3::new(4.0, 0.0, 0.0)];

// ---------------------------------------------------------------- lines ----

#[test]
fn a_segment_is_a_quad_across_its_width_facing_the_camera() {
    // Facing -Z, along +X: side = (0,0,-1) x (1,0,0) = (0,-1,0), so the left
    // vertex is below the line.
    let o = write(&LINE, &flat());
    assert_eq!((o.vertices.len(), o.indices.len()), (4, 6));
    near(o.pos(0), v3(0.0, -0.5, 0.0), 1e-6, "left start");
    near(o.pos(1), v3(0.0, 0.5, 0.0), 1e-6, "right start");
    near(o.pos(2), v3(4.0, -0.5, 0.0), 1e-6, "left end");
    near(o.pos(3), v3(4.0, 0.5, 0.0), 1e-6, "right end");
    for v in &o.vertices {
        near(v.normal, v3(0.0, 0.0, -1.0), 1e-6, "normal");
    }
    assert_eq!(o.indices, [0, 1, 2, 1, 3, 2]);
}

#[test]
fn a_view_aligned_ribbon_turns_to_each_camera() {
    let line = [v3(0.0, 0.0, 0.0), v3(4.0, 0.0, 0.0)];
    // A camera above: the width runs along Z, the normal points up.
    let up = RibbonStyle::new(Alignment::View {
        eye: v3(2.0, 10.0, 0.0),
    });
    let o = write(&line, &up);
    near(o.vertices[0].normal, v3(0.0, 1.0, 0.0), 1e-5, "normal up");
    for k in 0..4 {
        close(o.pos(k).y, 0.0, 1e-5, "in the XZ plane");
        close(o.pos(k).z.abs(), 0.5, 1e-5, "half a unit across");
    }
    // A camera in front, at the line's middle: the same as ViewDirection.
    let front = RibbonStyle::new(Alignment::View {
        eye: v3(2.0, 0.0, -10.0),
    });
    let a = write(&line, &front);
    let b = write(&line, &flat());
    for k in 0..4 {
        near(a.pos(k), b.pos(k), 1e-5, "front camera");
    }
}

#[test]
fn a_local_ribbon_lies_in_its_plane_whatever_the_camera_does() {
    let s = RibbonStyle::new(Alignment::Local {
        normal: v3(0.0, 1.0, 0.0),
    });
    let o = write(&LINE, &s);
    for k in 0..4 {
        close(o.pos(k).y, 0.0, 1e-6, "flat on the floor");
    }
    near(o.vertices[0].normal, v3(0.0, 1.0, 0.0), 1e-6, "normal");
}

#[test]
fn looking_straight_down_a_segment_still_gives_a_ribbon() {
    // The eye sits on the line's axis: no side from the view; one is made up.
    let s = RibbonStyle::new(Alignment::View {
        eye: v3(10.0, 0.0, 0.0),
    });
    let o = write(&LINE, &s);
    for k in 0..4 {
        assert!(o.pos(k).x.is_finite());
    }
    let across = o.pos(0) - o.pos(1);
    close(across.dot(across).sqrt(), 1.0, 1e-5, "full width");
    close(across.x, 0.0, 1e-5, "across the line");
}

#[test]
fn width_follows_its_curve_and_color_its_gradient() {
    // Width 1 at the start falling to 0 at the end; red to blue; opaque to clear.
    let keys = [
        CurveKey::new(0.0, 1.0, -1.0, -1.0),
        CurveKey::new(1.0, 0.0, -1.0, -1.0),
    ];
    let colors = [
        ColorKey::new(0.0, Color::rgb(255, 0, 0)),
        ColorKey::new(1.0, Color::rgb(0, 0, 255)),
    ];
    let alphas = [AlphaKey::new(0.0, 255), AlphaKey::new(1.0, 0)];
    let mut s = flat();
    s.width = Curve::new(&keys, Wrap::Clamp, Wrap::Clamp);
    s.width_scale = 2.0;
    s.color = Gradient::new(&colors, &alphas, GradientMode::Blend);
    let pts = [v3(0.0, 0.0, 0.0), v3(2.0, 0.0, 0.0), v3(4.0, 0.0, 0.0)];
    let o = write(&pts, &s);
    // Width 2 * (1 - t): 2 at the start, 1 in the middle, 0 at the end.
    close((o.pos(0) - o.pos(1)).y.abs(), 2.0, 1e-5, "start width");
    close((o.pos(2) - o.pos(3)).y.abs(), 1.0, 1e-5, "middle width");
    close((o.pos(4) - o.pos(5)).y.abs(), 0.0, 1e-5, "end width");
    assert_eq!(o.vertices[0].color, Color::rgba(255, 0, 0, 255));
    assert_eq!(o.vertices[2].color, s.color.evaluate(0.5));
    assert_eq!(o.vertices[5].color, Color::rgba(0, 0, 255, 0));
}

#[test]
fn uvs_stretch_or_tile_along_and_run_across() {
    let o = write(&LINE, &flat());
    let uv = |k: usize| (o.vertices[k].uv.x, o.vertices[k].uv.y);
    assert_eq!(
        [uv(0), uv(1), uv(2), uv(3)],
        [(0.0, 0.0), (0.0, 1.0), (1.0, 0.0), (1.0, 1.0)]
    );
    let mut t = flat();
    t.uv = UvMode::Tile(2.0);
    let o = write(&LINE, &t);
    close(o.vertices[2].uv.x, 2.0, 1e-6, "two repeats over 4 units");
}

// -------------------------------------------------------------- corners ----

const BEND: [Vec3; 3] = [
    Vec3::new(0.0, 0.0, 0.0),
    Vec3::new(4.0, 0.0, 0.0),
    Vec3::new(4.0, 4.0, 0.0),
];

#[test]
fn a_corner_is_mitered_to_keep_the_width() {
    let o = write(&BEND, &flat());
    assert_eq!((o.vertices.len(), o.indices.len()), (6, 12));
    // The sides are (0,-1,0) and (1,0,0); the miter is their bisector,
    // lengthened by 1/cos 45 deg: half a unit along both axes.
    near(o.pos(2), v3(4.5, -0.5, 0.0), 1e-5, "outer");
    near(o.pos(3), v3(3.5, 0.5, 0.0), 1e-5, "inner");
}

#[test]
fn a_sharp_corner_is_cut_at_the_miter_limit() {
    // Back on itself with a small angle: the miter would be ~11x half the width.
    let pts = [v3(0.0, 0.0, 0.0), v3(4.0, 0.0, 0.0), v3(0.0, 0.4, 0.0)];
    let mut s = flat();
    s.miter_limit = 2.0;
    let o = write_with(&pts, &s, false);
    let off = o.pos(2) - v3(4.0, 0.0, 0.0);
    close(
        off.dot(off).sqrt(),
        0.5 * 2.0,
        1e-5,
        "cut at twice the half width",
    );
    s.miter_limit = 0.0;
    let o = write_with(&pts, &s, false);
    let off = o.pos(2) - v3(4.0, 0.0, 0.0);
    close(off.dot(off).sqrt(), 0.5, 1e-5, "a limit under 1 is 1");
}

#[test]
fn a_round_corner_sweeps_an_arc_on_its_outer_side() {
    let mut s = flat();
    s.corner_vertices = 2;
    let o = write(&BEND, &s);
    // Start pair, 2 + 2 arc pairs, end pair.
    assert_eq!(o.vertices.len(), 12);
    assert_eq!(s.max_counts(3), (12, 30));
    assert_eq!(o.indices.len(), 30);
    let corner = v3(4.0, 0.0, 0.0);
    for j in 0..4 {
        // The path turns toward +Y, so the arc is on the other side: the left.
        close(
            (o.pos(2 + 2 * j) - corner)
                .dot(o.pos(2 + 2 * j) - corner)
                .sqrt(),
            0.5,
            1e-5,
            "arc point on the circle",
        );
        near(o.pos(3 + 2 * j), v3(3.5, 0.5, 0.0), 1e-5, "inner stays put");
    }
    near(
        o.pos(2),
        v3(4.0, -0.5, 0.0),
        1e-5,
        "arc starts on the first side",
    );
    near(
        o.pos(8),
        v3(4.5, 0.0, 0.0),
        1e-5,
        "arc ends on the next side",
    );
    // The arc turns through the middle, a third of a quarter turn at a time.
    let r = 0.5;
    near(
        o.pos(4),
        v3(4.0 + r * 0.5, -r * 0.866_025_4, 0.0),
        1e-5,
        "30 degrees",
    );
    near(
        o.pos(6),
        v3(4.0 + r * 0.866_025_4, -r * 0.5, 0.0),
        1e-5,
        "60 degrees",
    );
}

#[test]
fn a_straight_run_gets_no_extra_corner_pairs() {
    let pts = [v3(0.0, 0.0, 0.0), v3(2.0, 0.0, 0.0), v3(4.0, 0.0, 0.0)];
    let mut s = flat();
    s.corner_vertices = 4;
    let o = write(&pts, &s);
    assert_eq!(o.vertices.len(), 6);
}

#[test]
fn a_turn_the_other_way_rounds_the_other_side() {
    let mut s = flat();
    s.corner_vertices = 3;
    let down = [v3(0.0, 0.0, 0.0), v3(4.0, 0.0, 0.0), v3(4.0, -4.0, 0.0)];
    let o = write(&down, &s);
    let corner = v3(4.0, 0.0, 0.0);
    // Arc on the right (+Y side) this time; the left is the inner miter.
    for j in 0..5 {
        let r = o.pos(3 + 2 * j) - corner;
        close(r.dot(r).sqrt(), 0.5, 1e-5, "arc on the circle");
    }
    near(o.pos(2), v3(3.5, -0.5, 0.0), 1e-5, "inner miter");
}

#[test]
fn a_u_turn_stays_finite_and_in_range() {
    let pts = [v3(0.0, 0.0, 0.0), v3(4.0, 0.0, 0.0), v3(0.0, 0.0, 0.0)];
    for corner in [0, 3] {
        let mut s = flat();
        s.corner_vertices = corner;
        // Rounded, the turn keeps every triangle facing front; mitered it folds.
        let o = write_with(&pts, &s, corner > 0);
        for v in &o.vertices {
            assert!(v.position.x.is_finite() && v.position.y.is_finite());
        }
    }
}

// ----------------------------------------------------------------- caps ----

#[test]
fn round_caps_are_quarter_circles_ending_in_a_point() {
    let mut s = flat();
    s.cap_vertices = 3;
    let o = write(&LINE, &s);
    assert_eq!(o.vertices.len(), 2 * (2 + 6));
    assert_eq!(s.max_counts(2), (16, 42));
    // Start cap first, tip first: the tip is half a unit behind the start.
    near(o.pos(0), v3(-0.5, 0.0, 0.0), 1e-5, "start tip");
    near(o.pos(1), v3(-0.5, 0.0, 0.0), 1e-5, "start tip, both sides");
    // The body's pairs, then the end cap, which ends in its tip.
    near(o.pos(6), v3(0.0, -0.5, 0.0), 1e-5, "start of the body");
    let last = o.vertices.len() - 1;
    near(o.pos(last), v3(4.5, 0.0, 0.0), 1e-5, "end tip");
    near(
        o.pos(last - 1),
        v3(4.5, 0.0, 0.0),
        1e-5,
        "end tip, both sides",
    );
    // Every cap vertex is half a unit from the end point.
    for k in 8..=last {
        let r = o.pos(k) - v3(4.0, 0.0, 0.0);
        close(r.dot(r).sqrt(), 0.5, 1e-5, "on the end circle");
    }
    // v runs across the cap: the middle of the tip is 0.5.
    close(o.vertices[0].uv.y, 0.5, 1e-6, "tip v");
    close(o.vertices[last].uv.y, 0.5, 1e-6, "tip v at the end");
    // A flat end has none of it.
    assert_eq!(write(&LINE, &flat()).vertices.len(), 4);
}

// ------------------------------------------------------ robustness, sizes ----

#[test]
fn duplicate_and_missing_points_draw_what_they_can() {
    let s = flat();
    for pts in [vec![], vec![v3(1.0, 2.0, 3.0)], vec![v3(1.0, 2.0, 3.0); 5]] {
        assert_eq!(write(&pts, &s).vertices.len(), 0);
    }
    // Repeats at the start and in the middle don't make gaps or NaNs.
    let pts = [
        v3(0.0, 0.0, 0.0),
        v3(0.0, 0.0, 0.0),
        v3(2.0, 0.0, 0.0),
        v3(2.0, 0.0, 0.0),
        v3(4.0, 0.0, 0.0),
    ];
    let o = write(&pts, &s);
    assert_eq!(o.vertices.len(), 10);
    for (k, p) in pts.iter().enumerate() {
        near(o.pos(2 * k), *p + v3(0.0, -0.5, 0.0), 1e-5, "left");
        near(o.pos(2 * k + 1), *p + v3(0.0, 0.5, 0.0), 1e-5, "right");
    }
}

#[test]
fn a_strand_that_doesnt_fit_is_refused_and_changes_nothing() {
    let mut v = [BLANK; 10];
    let mut i = [0u16; 60];
    let mut w = RibbonWriter::new(&mut v, &mut i);
    w.line(&LINE, &flat()).unwrap();
    assert_eq!(w.counts(), (4, 6));
    // 5 points need 10 vertices; 6 are left.
    let five = [v3(0.0, 1.0, 0.0); 5];
    let mut moving = five;
    moving[4].x = 1.0;
    assert_eq!(
        w.line(&moving, &flat()),
        Err(RibbonError::TooManyVertices { need: 14, max: 10 })
    );
    assert_eq!(w.counts(), (4, 6));
    // A NaN anywhere is refused before anything is written.
    let mut bad = LINE;
    bad[1].y = f32::NAN;
    assert_eq!(
        w.line(&bad, &flat()),
        Err(RibbonError::NonFinite { point: 1 })
    );
    assert_eq!(w.counts(), (4, 6));
    // Worst case counts: a corner style that can't be guaranteed is refused
    // even though a straight strand would fit.
    let mut round = flat();
    round.corner_vertices = 8;
    assert!(matches!(
        w.line(
            &[v3(0.0, 1.0, 0.0), v3(1.0, 1.0, 0.0), v3(2.0, 1.0, 0.0)],
            &round
        ),
        Err(RibbonError::TooManyVertices { .. })
    ));
    w.clear();
    assert_eq!(w.counts(), (0, 0));
}

#[test]
fn the_index_slice_is_checked_too() {
    let mut v = [BLANK; 8];
    let mut i = [0u16; 5];
    let mut w = RibbonWriter::new(&mut v, &mut i);
    assert_eq!(
        w.line(&LINE, &flat()),
        Err(RibbonError::TooManyIndices { need: 6, max: 5 })
    );
}

#[test]
fn strands_share_a_writer_and_their_indices_stay_apart() {
    let mut v = [BLANK; 16];
    let mut i = [0u16; 48];
    let mut w = RibbonWriter::new(&mut v, &mut i);
    w.line(&LINE, &flat()).unwrap();
    w.line(&[v3(0.0, 2.0, 0.0), v3(4.0, 2.0, 0.0)], &flat())
        .unwrap();
    assert_eq!(w.counts(), (8, 12));
    let mesh = w.mesh();
    check(&mesh);
    // The second quad's triangles use only its own vertices.
    assert!(mesh.indices[6..].iter().all(|&k| (4..8).contains(&k)));
}

#[test]
fn the_vertex_count_stays_inside_what_each_target_takes() {
    // The consoles draw no dynamic meshes: a writer limited to their caps
    // refuses every strand, and writes nothing.
    for caps in [Caps::N64, Caps::N64_EXPANDED, Caps::N3DS, Caps::N3DS_NEW] {
        let mut v = [BLANK; 8];
        let mut i = [0u16; 12];
        let mut w =
            RibbonWriter::new(&mut v, &mut i).with_max_vertices(caps.max_dynamic_vertices as usize);
        assert_eq!(
            w.line(&LINE, &flat()),
            Err(RibbonError::TooManyVertices { need: 4, max: 0 })
        );
        assert_eq!(w.counts(), (0, 0));
    }
    // The PC and the Web take what the mesh format does: a long, curly
    // strand with round corners and caps fits exactly where its worst case
    // does.
    for caps in [Caps::PC, Caps::WEB] {
        let max = caps.max_dynamic_vertices as usize;
        let mut s = flat();
        s.corner_vertices = 3;
        s.cap_vertices = 4;
        let n = (1..).find(|&n| s.max_counts(n).0 > max).unwrap() - 1;
        assert!(s.max_counts(n).0 <= max && s.max_counts(n + 1).0 > max);
        let pts: Vec<Vec3> = (0..n)
            .map(|k| v3(k as f32, if k % 2 == 0 { 0.0 } else { 1.0 }, 0.0))
            .collect();
        let mut v = vec![BLANK; max];
        let mut i = vec![0u16; 3 * max];
        let mut w = RibbonWriter::new(&mut v, &mut i).with_max_vertices(max);
        w.line(&pts, &s).unwrap();
        assert!(w.counts().0 <= max);
        check(&w.mesh());
        assert!(matches!(
            w.line(&pts[..2], &s),
            Err(RibbonError::TooManyVertices { .. })
        ));
    }
}

/// Small deterministic generator for the wild-input test.
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }
    fn unit(&mut self) -> f32 {
        self.next() as f32 / (1u64 << 31) as f32
    }
    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        lo + (hi - lo) * self.unit()
    }
}

#[test]
fn wild_strands_always_give_a_valid_mesh() {
    let mut rng = Lcg(7);
    let mut v = vec![BLANK; 1 << 14];
    let mut i = vec![0u16; 3 << 14];
    for round in 0..400 {
        let n = 2 + (rng.next() % 20) as usize;
        let scale = if round % 7 == 0 { 1.0e5 } else { 3.0 };
        let mut pts: Vec<Vec3> = (0..n)
            .map(|_| {
                v3(
                    rng.range(-scale, scale),
                    rng.range(-scale, scale),
                    rng.range(-scale, scale),
                )
            })
            .collect();
        // Repeats and axis-aligned runs.
        for k in 1..n {
            match rng.next() % 6 {
                0 => pts[k] = pts[k - 1],
                1 => pts[k].y = pts[k - 1].y,
                2 => pts[k] = pts[k - 1] + (pts[k - 1] - pts[k.saturating_sub(2)]),
                _ => {}
            }
        }
        let eye = if rng.next().is_multiple_of(3) {
            pts[n / 2]
        } else {
            v3(1.0, 5.0, -9.0)
        };
        let alignment = match rng.next() % 3 {
            0 => Alignment::View { eye },
            1 => Alignment::ViewDirection {
                forward: v3(rng.range(-1.0, 1.0), rng.range(-1.0, 1.0), 1.0),
            },
            _ => Alignment::Local {
                normal: v3(
                    0.0,
                    0.0,
                    if rng.next().is_multiple_of(5) {
                        0.0
                    } else {
                        1.0
                    },
                ),
            },
        };
        let mut s = RibbonStyle::new(alignment);
        s.corner_vertices = (rng.next() % 4) as u8;
        s.cap_vertices = (rng.next() % 4) as u8;
        s.width_scale = rng.range(-0.5, 3.0);
        s.miter_limit = rng.range(0.0, 6.0);
        let mut w = RibbonWriter::new(&mut v, &mut i);
        w.line(&pts, &s).unwrap();
        w.mesh()
            .check(65_536)
            .unwrap_or_else(|e| panic!("round {round}: {e:?}"));
        let (nv, ni) = w.counts();
        let (mv, mi) = s.max_counts(n);
        assert!(nv <= mv && ni <= mi, "round {round}");
        for k in w.mesh().vertices {
            assert!(
                k.position.x.abs() < 1.0e7,
                "round {round}: {:?}",
                k.position
            );
        }
    }
}

// ---------------------------------------------------------------- strand ----

struct Spiral;

impl Strand for Spiral {
    fn len(&self) -> usize {
        3
    }
    fn point(&self, i: usize) -> Vec3 {
        v3(i as f32, 0.0, 0.0)
    }
    fn param(&self, i: usize) -> Option<f32> {
        // A custom parameter: the gradient is read at 0, 1, 1.
        Some([0.0, 1.0, 5.0][i])
    }
}

#[test]
fn a_custom_strand_can_name_its_own_parameter() {
    let colors = [
        ColorKey::new(0.0, Color::rgb(255, 0, 0)),
        ColorKey::new(1.0, Color::rgb(0, 255, 0)),
    ];
    let alphas = [AlphaKey::new(0.0, 255)];
    let mut s = flat();
    s.color = Gradient::new(&colors, &alphas, GradientMode::Blend);
    let mut v = [BLANK; 8];
    let mut i = [0u16; 24];
    let mut w = RibbonWriter::new(&mut v, &mut i);
    w.strand(&Spiral, &s).unwrap();
    assert_eq!(v[0].color, Color::rgb(255, 0, 0));
    assert_eq!(v[2].color, Color::rgb(0, 255, 0), "1.0");
    assert_eq!(v[4].color, Color::rgb(0, 255, 0), "5.0 clamps to 1");
}

// ----------------------------------------------------------------- trail ----

fn trail_config() -> TrailConfig {
    TrailConfig {
        lifetime: 1.0,
        min_vertex_distance: 0.5,
        emitting: true,
        along: Along::Length,
    }
}

fn points_of<S: Strand>(s: &S) -> Vec<Vec3> {
    (0..s.len()).map(|i| s.point(i)).collect()
}

#[test]
fn a_trail_keeps_a_point_per_minimum_distance_and_follows_the_live_position() {
    let mut t = Trail::<16>::new(trail_config());
    t.update(0.1, v3(0.0, 0.0, 0.0));
    assert_eq!(
        (t.kept(), t.len()),
        (1, 1),
        "the first point is kept at once"
    );
    t.update(0.1, v3(0.3, 0.0, 0.0));
    assert_eq!(t.kept(), 1, "0.3 is under the 0.5 distance");
    assert_eq!(
        points_of(&t),
        [v3(0.3, 0.0, 0.0), v3(0.0, 0.0, 0.0)],
        "the live position is the newest point"
    );
    t.update(0.1, v3(0.6, 0.0, 0.0));
    assert_eq!(t.kept(), 2);
    assert_eq!(points_of(&t), [v3(0.6, 0.0, 0.0), v3(0.0, 0.0, 0.0)]);
    t.update(0.1, v3(1.0, 0.0, 0.0));
    t.update(0.1, v3(1.4, 0.0, 0.0));
    assert_eq!(
        points_of(&t),
        [v3(1.4, 0.0, 0.0), v3(0.6, 0.0, 0.0), v3(0.0, 0.0, 0.0)],
        "1.0 is 0.4 from 0.6 (not kept); 1.4 is 0.8 from it (kept, and the head)"
    );
}

#[test]
fn a_zero_minimum_distance_keeps_a_point_every_update() {
    let mut t = Trail::<8>::new(TrailConfig {
        min_vertex_distance: 0.0,
        ..trail_config()
    });
    for k in 0..5 {
        t.update(0.01, v3(k as f32 * 0.001, 0.0, 0.0));
    }
    assert_eq!(t.kept(), 5);
}

#[test]
fn points_expire_after_their_lifetime() {
    let mut t = Trail::<16>::new(trail_config());
    for k in 0..6 {
        t.update(0.25, v3(k as f32, 0.0, 0.0));
    }
    // Ages after the 6th update: 1.25 (x=0), 1.0 (x=1), 0.75, 0.5, 0.25, 0.
    // A point is alive while age < lifetime.
    assert_eq!(t.kept(), 4);
    assert_eq!(points_of(&t)[3], v3(2.0, 0.0, 0.0));
    // The object stops: the trail drains, then is empty.
    for _ in 0..4 {
        t.update(0.25, v3(5.0, 0.0, 0.0));
    }
    assert_eq!(t.kept(), 1, "the stopped object's own point");
    // A second later everything has expired; the first point after that is
    // kept at once, and one point draws nothing.
    t.update(1.0, v3(5.0, 0.0, 0.0));
    assert_eq!((t.kept(), t.len()), (1, 1));
    let mut v = [BLANK; 8];
    let mut i = [0u16; 24];
    let mut w = RibbonWriter::new(&mut v, &mut i);
    w.strand(&t, &flat()).unwrap();
    assert_eq!(w.counts(), (0, 0));
}

#[test]
fn a_trail_that_is_not_emitting_runs_out_and_clear_empties_it() {
    let mut t = Trail::<16>::new(trail_config());
    for k in 0..4 {
        t.update(0.1, v3(k as f32, 0.0, 0.0));
    }
    t.set_emitting(false);
    t.update(0.1, v3(10.0, 0.0, 0.0));
    assert_eq!(t.kept(), 4, "no new point while off");
    assert_eq!(t.len(), 4, "and the live position is not part of it");
    assert!(!points_of(&t).contains(&v3(10.0, 0.0, 0.0)));
    t.update(1.0, v3(11.0, 0.0, 0.0));
    assert_eq!(t.kept(), 0, "everything has outlived its second");
    t.set_emitting(true);
    t.update(0.1, v3(12.0, 0.0, 0.0));
    assert_eq!(t.kept(), 1);
    t.clear();
    assert_eq!((t.kept(), t.len()), (0, 0));
    t.update(0.1, v3(20.0, 0.0, 0.0));
    assert_eq!(
        points_of(&t),
        [v3(20.0, 0.0, 0.0)],
        "starts over where it is"
    );
}

#[test]
fn a_full_trail_drops_its_oldest_point() {
    let mut t = Trail::<4>::new(TrailConfig {
        lifetime: 100.0,
        ..trail_config()
    });
    for k in 0..10 {
        t.update(0.01, v3(k as f32, 0.0, 0.0));
    }
    assert_eq!(t.kept(), 4);
    assert_eq!(
        points_of(&t),
        [
            v3(9.0, 0.0, 0.0),
            v3(8.0, 0.0, 0.0),
            v3(7.0, 0.0, 0.0),
            v3(6.0, 0.0, 0.0)
        ],
        "newest first, the four newest"
    );
}

#[test]
fn a_trail_ignores_wild_input() {
    let mut t = Trail::<4>::new(trail_config());
    t.update(0.1, v3(0.0, 0.0, 0.0));
    t.update(f32::NAN, v3(1.0, 0.0, 0.0));
    t.update(-1.0, v3(2.0, 0.0, 0.0));
    t.update(0.1, v3(f32::INFINITY, 0.0, 0.0));
    assert!(points_of(&t).iter().all(|p| p.x.is_finite()));
    assert_eq!(
        t.kept(),
        3,
        "a bad dt ages nothing; a bad position is dropped"
    );
    Trail::<0>::new(trail_config()).update(1.0, Vec3::ZERO);
}

#[test]
fn a_trail_can_read_its_gradient_by_length_or_by_age() {
    let mut t = Trail::<16>::new(TrailConfig {
        lifetime: 2.0,
        ..trail_config()
    });
    for k in 0..5 {
        t.update(0.25, v3(k as f32, 0.0, 0.0));
    }
    // Ages: 1.0, 0.75, 0.5, 0.25, 0 (newest first: 0, .25, .5, .75, 1).
    assert_eq!(t.param(0), None);
    t.config.along = Along::Age;
    let ps: Vec<f32> = (0..t.len()).map(|i| t.param(i).unwrap()).collect();
    assert_eq!(ps, [0.0, 0.125, 0.25, 0.375, 0.5]);
}

#[test]
fn a_trail_draws_as_a_tapering_ribbon() {
    let keys = [
        CurveKey::new(0.0, 1.0, -1.0, -1.0),
        CurveKey::new(1.0, 0.0, -1.0, -1.0),
    ];
    let mut s = flat();
    s.width = Curve::new(&keys, Wrap::Clamp, Wrap::Clamp);
    let mut t = Trail::<16>::new(trail_config());
    for k in 0..5 {
        t.update(0.05, v3(k as f32 * 0.5, 0.0, 0.0));
    }
    let mut v = [BLANK; 64];
    let mut i = [0u16; 192];
    let mut w = RibbonWriter::new(&mut v, &mut i);
    w.strand(&t, &s).unwrap();
    assert_eq!(w.counts().0, 10);
    let m = w.mesh();
    check(&m);
    // The newest point (the head, x = 2) is the wide end; the oldest is a point.
    close(
        (m.vertices[0].position - m.vertices[1].position).y.abs(),
        1.0,
        1e-5,
        "head",
    );
    close(
        (m.vertices[8].position - m.vertices[9].position).y.abs(),
        0.0,
        1e-5,
        "tail",
    );
}

// ------------------------------------------------------------------ rope ----

fn lengths(r: &[Vec3]) -> Vec<f32> {
    r.windows(2)
        .map(|w| {
            let d = w[1] - w[0];
            d.dot(d).sqrt()
        })
        .collect()
}

#[test]
fn a_pinned_rope_sags_between_its_ends_and_keeps_its_length() {
    let cfg = RopeConfig {
        damping: 2.0,
        iterations: 24,
    };
    let (a, b) = (v3(0.0, 0.0, 0.0), v3(4.0, 0.0, 0.0));
    let mut r = Rope::<9>::new(a, b, 5.0, cfg);
    close(r.segment_length(), 5.0 / 8.0, 1e-6, "segment");
    for _ in 0..600 {
        r.step(1.0 / 60.0, v3(0.0, -10.0, 0.0), Some(a), Some(b));
    }
    let p = r.points();
    assert_eq!((p[0], p[8]), (a, b), "pinned ends stay exactly");
    for l in lengths(p) {
        close(l, 5.0 / 8.0, 0.05 * 5.0 / 8.0, "segment length");
    }
    // Hanging between two points: lowest in the middle, symmetric.
    assert!(p[4].y < -0.8, "sags: {:?}", p[4]);
    assert!(p.iter().all(|q| q.y <= 1e-4));
    for k in 0..4 {
        close(p[k].y, p[8 - k].y, 5e-3, "symmetric");
        close(p[k].x + p[8 - k].x, 4.0, 5e-3, "mirrored about the middle");
    }
}

#[test]
fn pinned_ends_pulled_past_the_length_make_a_straight_line() {
    let mut r = Rope::<5>::new(Vec3::ZERO, v3(4.0, 0.0, 0.0), 4.0, RopeConfig::DEFAULT);
    let end = v3(10.0, 0.0, 0.0);
    for _ in 0..120 {
        r.step(1.0 / 60.0, v3(0.0, -10.0, 0.0), Some(Vec3::ZERO), Some(end));
    }
    let p = r.points();
    assert_eq!(p[4], end);
    for q in p {
        assert!(q.y.abs() < 1e-3, "taut: {q:?}");
    }
}

#[test]
fn a_rope_pinned_at_one_end_hangs_from_it() {
    let cfg = RopeConfig {
        damping: 3.0,
        iterations: 16,
    };
    let top = v3(0.0, 5.0, 0.0);
    let mut r = Rope::<6>::new(top, top + v3(3.0, 0.0, 0.0), 3.0, cfg);
    for _ in 0..900 {
        r.step(1.0 / 60.0, v3(0.0, -10.0, 0.0), Some(top), None);
    }
    let p = r.points();
    assert_eq!(p[0], top);
    near(
        p[5],
        v3(0.0, 2.0, 0.0),
        0.05,
        "the free end hangs straight down",
    );
}

#[test]
fn a_rope_that_follows_a_moving_end_is_deterministic() {
    let cfg = RopeConfig::DEFAULT;
    let run = || {
        let mut r = Rope::<12>::new(Vec3::ZERO, v3(3.0, 0.0, 0.0), 4.0, cfg);
        for k in 0..200 {
            let t = k as f32 / 60.0;
            let end = v3(3.0 + (t * 2.0).sin(), (t * 3.0).cos(), 0.0);
            r.step(1.0 / 60.0, v3(0.0, -9.8, 0.0), Some(Vec3::ZERO), Some(end));
        }
        *r.points()
    };
    let (a, b) = (run(), run());
    for k in 0..12 {
        assert_eq!(a[k].x.to_bits(), b[k].x.to_bits());
        assert_eq!(a[k].y.to_bits(), b[k].y.to_bits());
        assert_eq!(a[k].z.to_bits(), b[k].z.to_bits());
    }
}

#[test]
fn a_rope_ignores_a_step_it_cannot_take() {
    let mut r = Rope::<4>::new(Vec3::ZERO, v3(3.0, 0.0, 0.0), 3.0, RopeConfig::DEFAULT);
    let before = *r.points();
    r.step(0.0, v3(0.0, -10.0, 0.0), None, None);
    r.step(-1.0, v3(0.0, -10.0, 0.0), None, None);
    r.step(f32::NAN, v3(0.0, -10.0, 0.0), None, None);
    r.step(0.1, v3(f32::NAN, 0.0, 0.0), None, None);
    r.step(0.1, Vec3::ZERO, Some(v3(f32::INFINITY, 0.0, 0.0)), None);
    assert_eq!(*r.points(), before);
    // Coincident ends lay it out hanging down.
    let r = Rope::<3>::new(Vec3::ZERO, Vec3::ZERO, 2.0, RopeConfig::DEFAULT);
    near(r.points()[2], v3(0.0, -2.0, 0.0), 1e-6, "hangs");
}

#[test]
fn a_rope_draws_as_a_ribbon_between_its_ends() {
    let cfg = RopeConfig::DEFAULT;
    let (a, b) = (v3(0.0, 0.0, 0.0), v3(3.0, 0.0, 0.0));
    let mut r = Rope::<16>::new(a, b, 3.4, cfg);
    for _ in 0..60 {
        r.step(1.0 / 60.0, v3(0.0, -10.0, 0.0), Some(a), Some(b));
    }
    let mut s = flat();
    s.width_scale = 0.2;
    s.corner_vertices = 1;
    let mut v = vec![BLANK; 256];
    let mut i = vec![0u16; 768];
    let mut w = RibbonWriter::new(&mut v, &mut i);
    w.strand(&r, &s).unwrap();
    let (nv, _) = w.counts();
    assert!(nv >= 32 && nv <= s.max_counts(16).0, "{nv}");
    check(&w.mesh());
}
