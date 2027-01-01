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
