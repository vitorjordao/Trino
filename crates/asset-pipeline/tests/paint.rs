//! Painted masks (issue #372, ADR 0128): the file, the brush, the fill, the
//! automatic masks' arithmetic and the transfer to a changed mesh.

use trino_asset_pipeline::paint::*;
use trino_core::{Mat34, Vec3};

/// A flat grid of `n` x `n` quads over `side` meters, at height `y`,
/// facing up.
fn grid(n: usize, side: f32, y: f32) -> PaintMesh {
    let mut mesh = PaintMesh::default();
    for j in 0..=n {
        for i in 0..=n {
            let at = |k: usize| side * k as f32 / n as f32;
            mesh.positions.push([at(i), y, at(j)]);
            mesh.normals.push([0.0, 1.0, 0.0]);
        }
    }
    for j in 0..n {
        for i in 0..n {
            let a = (j * (n + 1) + i) as u16;
            let (b, c, d) = (a + 1, a + n as u16 + 1, a + n as u16 + 2);
            mesh.indices.extend([a, c, b, b, c, d]);
        }
    }
    mesh
}

fn full(value: u8) -> Texel {
    Texel { value, cover: 255 }
}

/// Paint with a fill under `x < 1`, a soft dab and a smoothing over it.
fn painted(mesh: &PaintMesh) -> Paint {
    let mut paint = Paint::new(mesh);
    let filter = Where::parse("x < 1.0").unwrap();
    fill(&mut paint, mesh, Channel::Dirt, full(200), Some(&filter));
    let mut dab = Stroke::new(&paint, Channel::Wet, Tool::Paint, 255);
    dab.dab(&mut paint, mesh, [1.5, 0.0, 1.5], 0.9, 0.7, 0.8, None);
    let mut smooth = Stroke::new(&paint, Channel::Wet, Tool::Smooth, 0);
    smooth.dab(&mut paint, mesh, [1.5, 0.0, 1.5], 1.5, 0.5, 1.0, None);
    paint
}

#[test]
fn a_file_says_what_was_painted() {
    let mesh = grid(8, 2.0, 0.0);
    let paint = painted(&mesh);
    let bytes = paint.write();
    let read = Paint::parse(&bytes).unwrap();
    assert_eq!(read, paint);
    assert!(read.matches(&mesh));
    assert!(read.covered(Channel::Dirt) > 0 && read.covered(Channel::Wet) > 0);
    assert_eq!(read.covered(Channel::Entry), 0);
    // Written again it is the same bytes.
    assert_eq!(read.write(), bytes);
    // Nothing painted keeps no channel.
    let empty = Paint::new(&mesh);
    assert!(Paint::parse(&empty.write()).unwrap().is_empty());
}

#[test]
fn a_damaged_file_is_an_error_not_a_panic() {
    let bytes = painted(&grid(4, 2.0, 0.0)).write();
    for n in 0..bytes.len() {
        assert!(Paint::parse(&bytes[..n]).is_err(), "cut at {n}");
    }
    for at in 0..bytes.len() {
        for bit in 0..8 {
            let mut b = bytes.clone();
            b[at] ^= 1 << bit;
            if let Ok(p) = Paint::parse(&b) {
                // Whatever parses writes back and parses again.
                assert_eq!(Paint::parse(&p.write()).unwrap().vertices(), p.vertices());
            }
        }
    }
    // Counts that ask for more than the file could hold allocate nothing.
    let mut huge = bytes.clone();
    huge[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Paint::parse(&huge).unwrap_err().contains("bytes"));
    let mut version = bytes.clone();
    version[4] = 2;
    assert!(Paint::parse(&version).unwrap_err().contains("version 2"));
}

#[test]
fn the_falloff_is_full_inside_and_nothing_at_the_rim() {
    for soft in [0.0, 0.25, 1.0] {
        let mut last = 1.0;
        for k in 0..=100 {
            let d = k as f32 / 100.0 * 2.0;
            let w = falloff(d, 2.0, soft);
            assert!((0.0..=1.0).contains(&w) && w <= last, "{soft} {d} {w}");
            last = w;
        }
        assert_eq!(falloff(0.0, 2.0, soft), 1.0);
        assert_eq!(falloff(2.0, 2.0, soft), 0.0);
        assert_eq!(falloff(2.0 * (1.0 - soft) * 0.99, 2.0, soft), 1.0);
    }
    assert_eq!(falloff(0.0, 0.0, 0.5), 0.0);
    assert_eq!(falloff(f32::NAN, 1.0, 0.5), 0.0);
}

#[test]
fn a_brush_held_still_does_not_pile_up() {
    let mesh = grid(8, 2.0, 0.0);
    let mut once = Paint::new(&mesh);
    let mut held = Paint::new(&mesh);
    let mut a = Stroke::new(&once, Channel::Dirt, Tool::Paint, 255);
    let mut b = Stroke::new(&held, Channel::Dirt, Tool::Paint, 255);
    assert!(a.dab(&mut once, &mesh, [1.0, 0.0, 1.0], 0.6, 0.5, 0.5, None));
    for _ in 0..20 {
        b.dab(&mut held, &mesh, [1.0, 0.0, 1.0], 0.6, 0.5, 0.5, None);
    }
    assert_eq!(once, held);
    let centre = 4 * 9 + 4;
    assert_eq!(
        once.texel(Channel::Dirt, centre),
        Texel {
            value: 255,
            cover: 128
        }
    );
    // A second stroke does add.
    let mut c = Stroke::new(&once, Channel::Dirt, Tool::Paint, 255);
    c.dab(&mut once, &mesh, [1.0, 0.0, 1.0], 0.6, 0.5, 0.5, None);
    assert!(once.texel(Channel::Dirt, centre).cover > 128);
    // Erasing with full strength takes it all away.
    let mut e = Stroke::new(&once, Channel::Dirt, Tool::Erase, 0);
    e.dab(&mut once, &mesh, [1.0, 0.0, 1.0], 5.0, 0.0, 1.0, None);
    assert!(once.is_empty());
}

#[test]
fn hidden_sides_are_painted_only_when_asked() {
    // Two faces at one place, back to back.
    let mut mesh = grid(1, 1.0, 0.0);
    let under = grid(1, 1.0, 0.0);
    let first = mesh.positions.len() as u16;
    mesh.positions.extend(under.positions);
    mesh.normals.extend([[0.0, -1.0, 0.0]; 4]);
    mesh.indices
        .extend(under.indices.iter().rev().map(|i| i + first));
    let mut paint = Paint::new(&mesh);
    let mut seen = Stroke::new(&paint, Channel::Dirt, Tool::Paint, 255);
    seen.dab(
        &mut paint,
        &mesh,
        [0.5, 0.0, 0.5],
        2.0,
        0.0,
        1.0,
        Some([0.5, 3.0, 0.5]),
    );
    assert_eq!(paint.covered(Channel::Dirt), 4);
    assert_eq!(paint.texel(Channel::Dirt, 4).cover, 0);
    seen.dab(&mut paint, &mesh, [0.5, 0.0, 0.5], 2.0, 0.0, 1.0, None);
    assert_eq!(paint.covered(Channel::Dirt), 8);
}

#[test]
fn smoothing_evens_a_vertex_with_its_neighbours() {
    let mesh = grid(4, 2.0, 0.0);
    let mut paint = Paint::new(&mesh);
    let centre = 2 * 5 + 2;
    paint.channel_mut(Channel::Dirt)[centre] = full(255);
    let mut s = Stroke::new(&paint, Channel::Dirt, Tool::Smooth, 0);
    s.dab(&mut paint, &mesh, [1.0, 0.0, 1.0], 3.0, 0.0, 1.0, None);
    let middle = paint.texel(Channel::Dirt, centre);
    let beside = paint.texel(Channel::Dirt, centre + 1);
    assert!(middle.cover < 255 && middle.cover > 0, "{middle:?}");
    assert!(beside.cover > 0, "{beside:?}");
    assert_eq!(beside.value, 255);
}

#[test]
fn fill_reaches_the_vertices_the_condition_names() {
    let mesh = grid(4, 2.0, 0.0);
    let world = mesh.placed(&Mat34::from_rotation_scale_translation(
        Vec3::ZERO,
        Vec3::new(1.0, 1.0, 1.0),
        Vec3::new(0.0, 3.0, 0.0),
    ));
    let mut paint = Paint::new(&mesh);
    // The world's y, not the model's.
    let low = Where::parse("y < 0.5").unwrap();
    assert_eq!(
        fill(&mut paint, &world, Channel::Dirt, full(204), Some(&low)),
        0
    );
    let filter = Where::parse("y >= 3 && x <= 0.5 && ny > 0.9").unwrap();
    assert_eq!(
        fill(&mut paint, &world, Channel::Dirt, full(204), Some(&filter)),
        10
    );
    assert_eq!(fill(&mut paint, &world, Channel::Wet, full(1), None), 25);
    assert!(Where::parse("h < 1").unwrap_err().contains("`h`"));
    assert!(Where::parse("y = 1").unwrap_err().contains("comparison"));
    assert!(Where::parse("y < low").unwrap_err().contains("`low`"));
}

#[test]
fn a_mirrored_instance_keeps_its_normals_out() {
    let mesh = grid(1, 1.0, 0.0);
    let mirrored = mesh.placed(&Mat34::from_rotation_scale_translation(
        Vec3::ZERO,
        Vec3::new(-2.0, 0.5, 1.0),
        Vec3::ZERO,
    ));
    for n in &mirrored.normals {
        assert_eq!(*n, [0.0, 1.0, 0.0]);
    }
    assert_eq!(mirrored.positions[1][0], -2.0);
}

#[test]
fn surfaces_add_masks_then_paint_over_them() {
    let mut surf = PLAIN;
    add_mask(&mut surf, Channel::Dirt, 100);
    add_mask(&mut surf, Channel::Dirt, 60);
    add_mask(&mut surf, Channel::Occlusion, 55);
    add_mask(&mut surf, Channel::Wet, 10);
    assert_eq!(surf, [0, 100, 200, 10]);
    let mesh = grid(1, 1.0, 0.0);
    let mut paint = Paint::new(&mesh);
    // Paint takes a mask away where it covers, and halfway where half.
    paint.channel_mut(Channel::Dirt)[0] = full(0);
    paint.channel_mut(Channel::Occlusion)[0] = Texel {
        value: 255,
        cover: 128,
    };
    paint.channel_mut(Channel::Entry)[0] = full(3);
    paint.channel_mut(Channel::Entry)[1] = Texel {
        value: 3,
        cover: 127,
    };
    let mut a = surf;
    paint_over(&mut a, &paint, 0);
    assert_eq!(a, [3, 0, 255 - 155, 10]);
    let mut b = surf;
    paint_over(&mut b, &paint, 1);
    assert_eq!(b, surf);
    // A plain surface leaves a color alone; each channel darkens it.
    let color = [200, 180, 160, 255];
    assert_eq!(look(color, PLAIN), color);
    for surf in [[0, 255, 255, 0], [0, 0, 100, 0], [0, 0, 255, 255]] {
        let c = look(color, surf);
        assert!(
            c[0] < color[0] && c[1] < color[1] && c[2] < color[2],
            "{surf:?} {c:?}"
        );
        assert_eq!(c[3], 255);
    }
}

#[test]
fn the_automatic_masks_follow_their_numbers() {
    assert_eq!(ground_amount(Some(0.0), 0.6, 1.0), 255);
    assert_eq!(ground_amount(Some(-0.2), 0.6, 1.0), 255);
    assert_eq!(ground_amount(Some(0.3), 0.6, 1.0), 128);
    assert_eq!(ground_amount(Some(0.6), 0.6, 1.0), 0);
    assert_eq!(ground_amount(None, 0.6, 1.0), 0);
    assert_eq!(ground_amount(Some(0.0), 0.0, 1.0), 0);
    assert_eq!(occlusion_amount(0.5, 0.5), 64);
    assert_eq!(wet_amount(0.1, 0.2, 1.0), 255);
    assert_eq!(wet_amount(0.3, 0.2, 1.0), 0);
    // North is -Z.
    assert_eq!(moss_amount([0.0, 0.8, -0.6], 0.7, 0.5, 1.0), 255);
    assert_eq!(moss_amount([0.0, 0.8, 0.6], 0.7, 0.5, 1.0), 0);
    assert_eq!(moss_amount([0.0, 0.0, -1.0], 0.7, 0.5, 1.0), 0);
}

#[test]
fn a_mesh_only_reordered_keeps_every_texel() {
    let mesh = grid(4, 2.0, 0.0);
    let paint = painted(&mesh);
    let n = mesh.positions.len();
    let turned = PaintMesh {
        positions: mesh.positions.iter().rev().copied().collect(),
        normals: mesh.normals.iter().rev().copied().collect(),
        indices: mesh.indices.iter().map(|&i| (n - 1) as u16 - i).collect(),
    };
    assert!(!paint.matches(&turned));
    let (carried, report) = transfer(&paint, &turned);
    assert!(report.is_lossless(), "{}", report.message());
    assert!(carried.matches(&turned));
    for c in Channel::ALL {
        for v in 0..n {
            assert_eq!(carried.texel(c, v), paint.texel(c, n - 1 - v));
        }
    }
}

#[test]
fn a_finer_mesh_takes_the_paint_from_the_old_surface() {
    let coarse = grid(4, 2.0, 0.0);
    let paint = painted(&coarse);
    let fine = grid(8, 2.0, 0.0);
    let (carried, report) = transfer(&paint, &fine);
    assert!(!report.is_lossless());
    assert_eq!(report.lost, 0, "{}", report.message());
    assert_eq!(report.unreached, 0);
    assert!(report.moved > 0 && report.exact > 0 && report.farthest < 1e-3);
    // A vertex between a dirty one and a dirty one is dirty.
    assert_eq!(carried.texel(Channel::Dirt, 1), full(200));
}

#[test]
fn what_cannot_be_carried_is_said() {
    let mesh = grid(8, 2.0, 0.0);
    let mut paint = Paint::new(&mesh);
    fill(&mut paint, &mesh, Channel::Dirt, full(255), None);
    // The far half of the model went away; a roof appeared high above it.
    let mut new = grid(4, 1.0, 0.0);
    let roof = grid(1, 1.0, 5.0);
    let first = new.positions.len() as u16;
    new.positions.extend(roof.positions);
    new.normals.extend(roof.normals);
    new.indices.extend(roof.indices.iter().map(|i| i + first));
    let (carried, report) = transfer(&paint, &new);
    assert_eq!(report.unreached, 4, "{}", report.message());
    // The old vertices past the remaining quarter have nothing near.
    assert!(report.lost >= 81 - 36, "{}", report.message());
    assert!(report.message().contains("lost"));
    assert_eq!(carried.texel(Channel::Dirt, first as usize).cover, 0);
}

/// The same bytes on every machine: fill, dab, smooth and transfer, all in
/// float arithmetic that must not differ.
#[test]
fn a_painted_file_is_the_same_everywhere() {
    let coarse = grid(6, 2.0, 0.0);
    let world = coarse.placed(&Mat34::from_rotation_scale_translation(
        Vec3::new(0.2, 0.7, -0.3),
        Vec3::new(1.5, 1.0, 0.75),
        Vec3::new(3.0, -1.0, 2.0),
    ));
    let mut paint = Paint::new(&coarse);
    let mut stroke = Stroke::new(&paint, Channel::Dirt, Tool::Paint, 230);
    let at = world.positions[24];
    stroke.dab(&mut paint, &world, at, 1.3, 0.8, 0.9, None);
    let mut smooth = Stroke::new(&paint, Channel::Dirt, Tool::Smooth, 0);
    smooth.dab(&mut paint, &world, at, 2.0, 0.3, 0.6, None);
    let (carried, _) = transfer(&paint, &grid(9, 2.1, 0.01));
    let mut all = paint.write();
    all.extend(carried.write());
    let hash = all.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, &b| {
        (h ^ b as u64).wrapping_mul(0x100_0000_01b3)
    });
    assert_eq!(hash, 7_816_030_027_029_883_656, "{} bytes", all.len());
}

/// A back face added behind a painted wall is not the wall: it is at the same
/// places and takes none of the paint.
#[test]
fn a_face_added_behind_takes_no_paint() {
    let front = grid(2, 2.0, 0.0);
    let n = front.positions.len();
    let mut paint = Paint::new(&front);
    fill(&mut paint, &front, Channel::Dirt, full(200), None);
    let mut both = front.clone();
    both.positions.extend_from_slice(&front.positions);
    both.normals
        .extend(std::iter::repeat_n([0.0, -1.0, 0.0], n));
    // The same triangles wound the other way.
    let behind = front.indices.as_chunks::<3>().0.iter();
    both.indices.extend(behind.flat_map(|t| {
        let [a, b, c] = t.map(|i| i + n as u16);
        [a, c, b]
    }));
    let (carried, report) = transfer(&paint, &both);
    for v in 0..n {
        assert_eq!(carried.texel(Channel::Dirt, v), full(200), "front {v}");
        assert_eq!(carried.texel(Channel::Dirt, v + n).cover, 0, "back {v}");
    }
    assert_eq!((report.exact, report.unreached, report.lost), (n, n, 0));
}

#[test]
fn the_named_paths_of_many_texts_are_what_each_names() {
    let texts = vec![
        r#"(paint: Some("paint/a/b"), model: "models/x")"#.to_string(),
        r#"(paint: "assets/paint/c", note: "paint me") "paint/d""#.to_string(),
    ];
    let named = named_paths(&texts);
    let mut all: Vec<&str> = named.iter().copied().collect();
    all.sort_unstable();
    assert_eq!(all, ["assets/paint/c", "paint/a/b", "paint/d"]);
    for path in all {
        assert!(named_in(&texts, path), "{path}");
    }
}
