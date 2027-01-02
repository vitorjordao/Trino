//! Issue #374: the `TFOL` reader.

use trino_core::foliage::{
    Foliage, FoliageError, HEADER_BYTES, PATCH_BYTES, RUN_BYTES, SPECIES_BYTES, TFOL_MAGIC,
    TFOL_VERSION, pack_plant, pack_up, unpack_up,
};
use trino_core::{Color, Vec3};

/// One species, one patch, one run of two plants.
fn blob() -> Vec<u8> {
    let (min, max) = (Vec3::new(0.0, 0.0, 8.0), Vec3::new(4.0, 1.0, 12.0));
    let mut b = TFOL_MAGIC.to_vec();
    b.extend(TFOL_VERSION.to_le_bytes());
    b.extend(1u16.to_le_bytes());
    for n in [1u32, 1, 2] {
        b.extend(n.to_le_bytes());
    }
    b.extend(8.0f32.to_le_bytes());
    b.extend(77u32.to_le_bytes());
    b.extend([255, 0, 0, 0]);
    for v in [0i32, 1] {
        b.extend(v.to_le_bytes());
    }
    for v in [min.x, min.y, min.z, max.x, max.y, max.z] {
        b.extend(v.to_le_bytes());
    }
    for v in [0u32, 1] {
        b.extend(v.to_le_bytes());
    }
    b.extend([0, 0, 0, 0]);
    for v in [0u32, 2] {
        b.extend(v.to_le_bytes());
    }
    let up = Vec3::new(0.0, 1.0, 0.0);
    b.extend(pack_plant(
        (min, max),
        min,
        up,
        16384,
        1.0,
        [255, 128, 0],
        3,
    ));
    b.extend(pack_plant((min, max), max, up, 0, 1.5, [10, 20, 30], 200));
    b
}

#[test]
fn a_blob_reads_back() {
    let b = blob();
    let f = Foliage::parse(&b).unwrap();
    assert_eq!(f.species_count(), 1);
    assert_eq!(
        (f.species(0).unwrap().model.0, f.species(0).unwrap().wind),
        (77, 255)
    );
    assert!(f.species(1).is_none());
    assert_eq!((f.patch_count(), f.plant_count()), (1, 2));
    let patch = f.patches().next().unwrap();
    assert_eq!((patch.x, patch.z), (0, 1));
    let run = patch.runs().next().unwrap();
    assert_eq!((run.species, run.len()), (0, 2));
    let p = run.plant(0).unwrap();
    assert_eq!(p.pos, Vec3::new(0.0, 0.0, 8.0));
    assert_eq!(p.up, Vec3::new(0.0, 1.0, 0.0));
    assert_eq!((p.yaw, p.scale, p.rank), (16384, 1.0, 3));
    assert_eq!(p.tint, Color::rgba(255, 128, 0, 255));
    // A quarter turn about Y takes the model's X to -Z.
    let m = p.matrix();
    let x = m.transform_point(Vec3::new(1.0, 0.0, 0.0)) - p.pos;
    assert!(x.x.abs() < 2e-3 && (x.z + 1.0).abs() < 2e-3, "{x:?}");
    let q = run.plant(1).unwrap();
    assert_eq!((q.pos, q.scale), (Vec3::new(4.0, 1.0, 12.0), 1.5));
    assert!(run.plant(2).is_none());
}

#[test]
fn a_damaged_blob_is_refused() {
    let good = blob();
    let err = |f: &dyn Fn(&mut Vec<u8>)| {
        let mut b = good.clone();
        f(&mut b);
        Foliage::parse(&b).err()
    };
    use FoliageError::*;
    assert_eq!(err(&|b| b.truncate(10)), Some(Size));
    assert_eq!(err(&|b| b.truncate(b.len() - 1)), Some(Size));
    assert_eq!(err(&|b| b.push(0)), Some(Size));
    assert_eq!(err(&|b| b[0] = b'X'), Some(Magic));
    assert_eq!(err(&|b| b[4] = 9), Some(Version));
    // Counts that would wrap a 32-bit size.
    assert_eq!(err(&|b| b[8..12].fill(0xFF)), Some(Size));
    assert_eq!(err(&|b| b[20..24].fill(0)), Some(Value));
    let patch = HEADER_BYTES + SPECIES_BYTES;
    let run = patch + PATCH_BYTES;
    assert_eq!(RUN_BYTES, 12);
    assert_eq!(err(&|b| b[patch + 8..patch + 12].fill(0xFF)), Some(Value));
    assert_eq!(err(&|b| b[patch + 36] = 2), Some(Range));
    assert_eq!(err(&|b| b[run] = 1), Some(Range));
    assert_eq!(err(&|b| b[run + 8] = 3), Some(Range));
}

#[test]
fn up_vectors_survive_their_two_bytes() {
    assert_eq!(
        unpack_up(pack_up(Vec3::new(0.0, 1.0, 0.0))),
        Vec3::new(0.0, 1.0, 0.0)
    );
    for v in [
        Vec3::new(1.0, 0.0, 0.0),
        Vec3::new(0.0, -1.0, 0.0),
        Vec3::new(-0.6, 0.8, 0.0),
        Vec3::new(0.3, -0.5, 0.8),
        Vec3::new(-0.7, -0.1, -0.7),
    ] {
        let v = v.normalized();
        let got = unpack_up(pack_up(v));
        assert!(got.dot(v) > 0.999, "{v:?} {got:?}");
    }
    // No direction is straight up, not a NaN.
    assert_eq!(unpack_up(pack_up(Vec3::ZERO)), Vec3::new(0.0, 1.0, 0.0));
}

#[test]
fn a_plant_shrinks_and_widens_without_a_step_as_the_eye_walks_back() {
    use trino_core::foliage::FoliageView;
    let view = FoliageView::new(Vec3::new(0.0, 0.0, 0.0));
    for rank in [0u8, 64, 128, 200, 255] {
        let mut last = view.plant(0.0, rank).expect("whole near the eye");
        assert_eq!(last, (1.0, 1.0), "rank {rank}");
        // 5 cm steps out to past the end: neither factor jumps or grows back.
        let mut size = 1.0;
        for i in 1..1_300 {
            let d = i as f32 * 0.05;
            match view.plant(d, rank) {
                Some((wide, tall)) => {
                    assert!(d < view.far, "drawn at {d}");
                    assert!(tall <= size + 1e-6, "rank {rank} grew back at {d}");
                    assert!(
                        size - tall < 0.03,
                        "rank {rank} jumped at {d}: {size} to {tall}"
                    );
                    assert!(wide >= last.0 - 1e-6 && wide - last.0 < 0.01, "at {d}");
                    assert!(wide <= 2.0);
                    (last, size) = ((wide, tall), tall);
                }
                None => {
                    assert!(size < 0.03, "rank {rank} vanished at {d} from {size}");
                    size = 0.0;
                }
            }
        }
    }
    // A lower preset keeps the low ranks and drops the high ones.
    let half = FoliageView {
        density: 0.5,
        ..view
    };
    assert_eq!(half.plant(1.0, 0), Some((1.0, 1.0)));
    assert!(half.plant(1.0, 200).is_none());
    let none = FoliageView {
        density: 0.0,
        ..view
    };
    assert!(none.plant(1.0, 16).is_none());
}

#[test]
fn a_view_visits_the_plants_it_draws() {
    use trino_core::foliage::FoliageView;
    let bytes = blob();
    let f = Foliage::parse(&bytes).unwrap();
    let seen = |eye: Vec3| {
        let mut out = Vec::new();
        f.visit(&FoliageView::new(eye), |species, instance| {
            out.push((species, instance.tint));
        });
        out
    };
    // Beside them: both, with their tints.
    assert_eq!(
        seen(Vec3::new(2.0, 1.0, 10.0)),
        [
            (0, Color::rgba(255, 128, 0, 255)),
            (0, Color::rgba(10, 20, 30, 255))
        ]
    );
    // Half way out only the low rank is left, and past the end nothing.
    assert_eq!(seen(Vec3::new(2.0, 1.0, 50.0)).len(), 1);
    assert!(seen(Vec3::new(2.0, 1.0, 100.0)).is_empty());
}

/// Issue #374: a box out of the camera is dropped whole; one that crosses a
/// plane of the view, or holds the camera, is not.
#[test]
fn a_box_outside_the_view_is_not_visible() {
    use trino_core::render3d::{Camera3, DEFAULT_LIGHT, TnlContext};
    use trino_core::{Vec2, Vec3};
    let camera = Camera3 {
        eye: Vec3::new(0.0, 1.0, 0.0),
        target: Vec3::new(0.0, 1.0, 10.0),
        ..Camera3::DEFAULT
    };
    let ctx = TnlContext::new(&camera, &DEFAULT_LIGHT, Vec2::new(320.0, 240.0));
    let seen = |x: f32, y: f32, z: f32| {
        let at = Vec3::new(x, y, z);
        ctx.box_visible(at - Vec3::new(1.0, 1.0, 1.0), at + Vec3::new(1.0, 1.0, 1.0))
    };
    assert!(seen(0.0, 1.0, 10.0), "ahead");
    assert!(seen(0.0, 1.0, 0.0), "around the eye");
    assert!(!seen(0.0, 1.0, -10.0), "behind");
    assert!(!seen(60.0, 1.0, 10.0), "right");
    assert!(!seen(-60.0, 1.0, 10.0), "left");
    assert!(!seen(0.0, 60.0, 10.0), "above");
    assert!(!seen(0.0, -60.0, 10.0), "below");
    let wide = ctx.box_visible(Vec3::new(-80.0, 0.0, 9.0), Vec3::new(80.0, 2.0, 11.0));
    assert!(wide, "its corners are out, its middle is not");
}

/// Runs and plants are used once each, in order: a file cannot ask for its
/// plants over and over.
#[test]
fn shared_runs_and_plants_are_refused() {
    let good = blob();
    let patch = HEADER_BYTES + SPECIES_BYTES;
    let run = patch + PATCH_BYTES;
    // A second patch over the same run.
    let mut b = good.clone();
    let again = b[patch..patch + PATCH_BYTES].to_vec();
    b.splice(run..run, again);
    b[8] = 2;
    assert_eq!(Foliage::parse(&b).err(), Some(FoliageError::Range));
    // A second run, in the same patch, over the same plants.
    let mut b = good.clone();
    let again = b[run..run + RUN_BYTES].to_vec();
    b.splice(run..run, again);
    b[12] = 2;
    b[patch + 36] = 2;
    assert_eq!(Foliage::parse(&b).err(), Some(FoliageError::Range));
}

/// With cascaded maps a casting plant's size moves in steps (ADR 0135): a
/// walking eye changes it now and then, not at every step.
#[test]
fn a_stepped_size_holds_while_the_eye_walks() {
    use trino_core::foliage::FoliageView;
    let b = blob();
    let f = Foliage::parse(&b).unwrap();
    let sizes = |step: f32| {
        let mut all: Vec<[u32; 2]> = (0..400)
            .map(|i| {
                // 12 m to 32 m from the first plant: past `near`, where it widens.
                let view = FoliageView::new(Vec3::new(0.0, 0.0, -4.0 - 0.05 * i as f32));
                let mut of_first = None;
                f.visit_stepped(
                    &view,
                    |_| step,
                    |_, instance| {
                        let m = instance.matrix.m;
                        let size = |c: usize| {
                            (m[0][c] * m[0][c] + m[1][c] * m[1][c] + m[2][c] * m[2][c]).to_bits()
                        };
                        of_first.get_or_insert([size(0), size(1)]);
                    },
                );
                of_first.expect("drawn")
            })
            .collect();
        all.dedup();
        all.len()
    };
    let (smooth, stepped) = (sizes(0.0), sizes(1.0 / 16.0));
    assert!(smooth > 200 && stepped <= 20, "{smooth} {stepped}");
}
