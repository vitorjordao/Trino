//! `TPAL`, the table of a surface palette (issue #367, ADR 0123).

use trino_core::Color;
use trino_core::palette::{
    DIRT_PROJECT, ENTRY_PROJECT, ENTRY_UNTILE, ENTRY_USED, PaletteError, PaletteId, PalettePoint,
    PaletteShade, PaletteTexel, SurfacePalette, array_layers, blob_len, nearest_plane,
};
use trino_core::render::SpriteId;

/// A palette of `n` surfaces the way the bake writes it.
fn blob(n: usize) -> Vec<u8> {
    let layers = array_layers(n);
    let mut out = b"TPAL".to_vec();
    out.extend_from_slice(&[1, n as u8, layers as u8, DIRT_PROJECT]);
    out.extend_from_slice(&64u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    for v in [2.0f32, 0.2, 0.25, 6.0, 0.08, 0.03] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&7u32.to_le_bytes());
    for i in 0..4u8 {
        out.extend_from_slice(&[i, i, i, 255]);
    }
    for i in 0..n {
        out.extend_from_slice(&[i as u8, 100, 200, (i % 5) as u8]);
        out.extend_from_slice(&1.5f32.to_le_bytes());
        out.extend_from_slice(&1.0f32.to_le_bytes());
        let mut flags = ENTRY_USED;
        if i % 2 == 1 {
            flags |= ENTRY_UNTILE | ENTRY_PROJECT;
        }
        out.extend_from_slice(&[flags, i as u8, 0, 0]);
    }
    for array in [1000u32, 2000] {
        for i in 0..layers {
            out.extend_from_slice(&(array + i.min(n - 1) as u32).to_le_bytes());
        }
    }
    out
}

#[test]
fn layer_counts_never_read_as_a_cube_or_a_plain_texture() {
    let counts: Vec<usize> = (1..=16).map(array_layers).collect();
    assert_eq!(
        counts,
        [2, 2, 3, 4, 5, 7, 7, 8, 9, 10, 11, 13, 13, 14, 15, 16]
    );
    assert!(counts.iter().all(|&c| c > 1 && c % 6 != 0));
}

#[test]
fn a_palette_reads_back() {
    let bytes = blob(6);
    assert_eq!(bytes.len(), blob_len(6, 6));
    let p = SurfacePalette::parse(&bytes).unwrap();
    assert_eq!((p.len(), p.layers(), p.size()), (6, 7, (64, 32)));
    assert_eq!((p.span_m(), p.blend(), p.dirt_scale()), (2.0, 0.2, 0.25));
    assert_eq!(p.vary().brightness, 0.08);
    assert_eq!(p.dirt(), Some(SpriteId(7)));
    assert_eq!(p.tints()[3], Color::rgba(3, 3, 3, 255));
    let e = p.entry(5).unwrap();
    assert_eq!(e.mean, Color::rgb(5, 100, 200));
    assert_eq!((e.tint, e.uv_scale, e.gloss), (0, 1.5, 1.0));
    assert_eq!((e.layer, e.untile, e.project), (5, true, true));
    let first = p.entry(0).unwrap();
    assert_eq!((first.untile, first.project), (false, false));
    assert!(p.dirt_projected());
    assert!(p.entry(6).is_none());
    // The padded layer is the last surface's again.
    assert_eq!(p.color_layer(6), Some(SpriteId(1005)));
    assert_eq!(p.maps_layer(0), Some(SpriteId(2000)));
    assert_eq!(p.color_layer(7), None);
}

#[test]
fn a_damaged_palette_is_refused() {
    let good = blob(2);
    let with = |at: usize, value: u8| {
        let mut bytes = good.clone();
        bytes[at] = value;
        SurfacePalette::parse(&bytes).err()
    };
    assert_eq!(with(0, b'X'), Some(PaletteError::Magic));
    assert_eq!(with(4, 2), Some(PaletteError::Version(2)));
    assert_eq!(with(5, 0), Some(PaletteError::Entries(0)));
    assert_eq!(with(5, 17), Some(PaletteError::Entries(17)));
    assert_eq!(with(6, 6), Some(PaletteError::Layers { want: 2, got: 6 }));
    // Width 3: no mip chain.
    assert_eq!(with(8, 3), Some(PaletteError::Value("size")));
    // span_m's exponent byte raised: past its range.
    assert_eq!(with(15, 0x7f), Some(PaletteError::Value("span_m")));
    assert_eq!(with(59, 5), Some(PaletteError::Tint { entry: 0, tint: 5 }));
    // A header flag, an entry flag, a layer out of order, a reserved byte.
    assert_eq!(with(7, 2), Some(PaletteError::Flags(2)));
    assert_eq!(with(68, ENTRY_USED | 8), Some(PaletteError::Flags(9)));
    assert_eq!(with(69, 1), Some(PaletteError::Slot(0)));
    assert_eq!(with(70, 1), Some(PaletteError::Slot(0)));
    // An index without a surface holds only zeros, and is never the last.
    assert_eq!(with(68, 0), Some(PaletteError::Slot(0)));
    assert!(matches!(
        SurfacePalette::parse(&good[..good.len() - 1]),
        Err(PaletteError::Length { .. })
    ));
    assert_eq!(SurfacePalette::parse(&[]).err(), Some(PaletteError::Magic));
}

/// A host shows why a table was refused (the browsers' self-test prints it).
#[test]
fn a_refusal_says_why() {
    let why = |e: PaletteError| e.to_string();
    assert_eq!(why(PaletteError::Magic), "not a TPAL blob");
    assert_eq!(
        why(PaletteError::Length { want: 80, got: 12 }),
        "12 bytes where 80 are due"
    );
    assert_eq!(
        why(PaletteError::Tint { entry: 2, tint: 5 }),
        "index 2: tint slot 5 (0 to 4)"
    );
}

#[test]
fn an_unused_index_takes_no_layer() {
    // Surfaces 0 and 2: index 1 is free.
    let mut bytes = blob(3);
    let (entries, layers) = (56 + 3 * 16, 3);
    bytes[56 + 16..56 + 32].fill(0);
    bytes[56 + 32 + 13] = 1;
    bytes[6] = array_layers(2) as u8;
    bytes.truncate(entries);
    for array in [1000u32, 2000] {
        for i in [0, 2] {
            bytes.extend_from_slice(&(array + i).to_le_bytes());
        }
    }
    assert_eq!(bytes.len(), blob_len(3, 2));
    assert_ne!(layers, array_layers(2));
    let p = SurfacePalette::parse(&bytes).unwrap();
    assert_eq!((p.slots(), p.len(), p.layers()), (3, 2, 2));
    assert!(p.entry(1).is_none());
    assert_eq!(p.entry(2).unwrap().layer, 1);
    assert_eq!(p.color_layer(1), Some(SpriteId(1002)));

    // A last slot without a surface is refused.
    bytes[56 + 32..56 + 48].fill(0);
    assert_eq!(
        SurfacePalette::parse(&bytes).err(),
        Some(PaletteError::Entries(3))
    );
}

#[test]
fn a_palette_is_named_by_its_logical_path() {
    assert_eq!(
        PaletteId::from_name("surfaces/town").0,
        trino_core::asset_id("surfaces/town")
    );
}

/// One triangle, with a `SURF` section when `surf` is given.
fn triangle(flags: u32, surf: &[[u8; 4]]) -> Vec<u8> {
    let mut out = b"TMDL".to_vec();
    out.extend_from_slice(&3u32.to_le_bytes());
    out.extend_from_slice(&3u32.to_le_bytes());
    for v in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in [0.0f32, 0.0, 1.0].repeat(3) {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&[255; 12]);
    for i in [0u16, 1, 2] {
        out.extend_from_slice(&i.to_le_bytes());
    }
    if !surf.is_empty() {
        out.extend_from_slice(b"SURF");
        out.extend_from_slice(&(8 + 4 * surf.len() as u32).to_le_bytes());
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&0xC0FFEEu32.to_le_bytes());
        out.extend_from_slice(surf.as_flattened());
    }
    out
}

#[test]
fn surf_sections_parse_validate_and_survive_the_layout() {
    use trino_core::{Mesh, MeshError};
    let plain = triangle(0, &[]);
    let mesh = Mesh::from_tmdl(&plain).unwrap();
    assert!(!mesh.has_surf());
    assert_eq!(mesh.surf(0), None);
    assert_eq!(mesh.surf_palette(), None);

    let values = [[0, 0, 255, 0], [15, 200, 10, 7], [3, 255, 0, 255]];
    let blob = triangle(0, &values);
    let m = Mesh::from_tmdl(&blob).unwrap();
    let back = Mesh::from_layout(&blob, &m.layout(&blob));
    assert!(back.has_surf());
    assert_eq!(back.surf_palette(), Some(PaletteId(0xC0FFEE)));
    assert!((0..3).all(|i| back.surf(i) == Some(values[i])));

    // Too short, unknown flags, or an entry no palette has.
    let bad = |blob: Vec<u8>| Mesh::from_tmdl(&blob).err();
    assert_eq!(bad(triangle(0, &values[..2])), Some(MeshError::BadSection));
    assert_eq!(bad(triangle(1, &values)), Some(MeshError::BadSection));
    assert_eq!(
        bad(triangle(0, &[values[0], values[1], [16, 0, 0, 0]])),
        Some(MeshError::BadSection)
    );
}

/// Three surfaces meeting over a quarter, without variation or dirt.
fn shading_palette() -> Vec<u8> {
    let mut b = blob(3);
    b[16..20].copy_from_slice(&0.25f32.to_le_bytes());
    b[28..36].fill(0);
    b[36..40].fill(0);
    b
}

fn solid(color: [f32; 3], height: f32) -> PaletteTexel {
    PaletteTexel {
        color,
        maps: [0.5, 0.5, 0.25, height],
    }
}

fn point(entries: [u8; 3], bary: [f32; 3]) -> PalettePoint {
    PalettePoint {
        entries,
        bary,
        uv: [0.0, 0.0],
        world: [0.0; 3],
        normal: [0.0, 1.0, 0.0],
        dirt: 0.0,
        occlusion: 1.0,
    }
}

fn shade_at(entries: [u8; 3], bary: [f32; 3], heights: [f32; 3]) -> PaletteShade {
    let bytes = shading_palette();
    let palette = SurfacePalette::parse(&bytes).unwrap();
    let colors = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    palette.shade(
        &point(entries, bary),
        [Color::WHITE; 4],
        |e, _| solid(colors[e as usize], heights[e as usize]),
        |_| unreachable!("no dirt"),
    )
}

#[test]
fn a_gloss_multiplier_stops_at_a_mirrors() {
    let mut bytes = shading_palette();
    // Surface 0's multiplier: past the header's 56 bytes, its mean color and
    // its scale.
    bytes[64..68].copy_from_slice(&4.0f32.to_le_bytes());
    let palette = SurfacePalette::parse(&bytes).unwrap();
    // Roughness 0.25 times 4 would be a gloss of 3.
    let s = palette.shade(
        &point([0, 0, 0], [1.0, 0.0, 0.0]),
        [Color::WHITE; 4],
        |_, _| solid([1.0; 3], 0.5),
        |_| unreachable!("no dirt"),
    );
    assert_eq!(s.gloss, 1.0);
}

/// An untiled surface reads a second, turned copy of itself: the slopes it
/// finds there lie in the turned texture, and are turned back with it.
#[test]
fn an_untiled_normal_turns_with_its_picture() {
    let bytes = shading_palette();
    let palette = SurfacePalette::parse(&bytes).unwrap();
    // A slope toward +u in every texel.
    let tilt = 0.4 * 127.0;
    let texel = PaletteTexel {
        color: [1.0; 3],
        maps: [(128.0 + tilt) / 255.0, 128.0 / 255.0, 0.5, 0.5],
    };
    // Where the variation's noise takes the turned copy alone (surface 1 is
    // untiled).
    let mut at = point([1, 1, 1], [1.0, 0.0, 0.0]);
    at.world = [-0.6, 0.0, -1.23];
    let s = palette.shade(&at, [Color::WHITE; 4], |_, _| texel, |_| unreachable!());
    // The picture is read at k (c u - s v, s u + c v): a height that rises
    // toward -u' in it rises toward (-c, s) in u and v, and up the picture is
    // against v.
    let (c, sine) = (-0.689_540_5_f32, 0.724_247_1);
    let got = s.normal.map(|v| v * 255.0 - 128.0);
    assert!(
        (got[0] - c * tilt).abs() < 0.01 && (got[1] - sine * tilt).abs() < 0.01,
        "{got:?}"
    );
}

#[test]
fn one_surface_is_itself_wherever_it_is() {
    for bary in [[1.0, 0.0, 0.0], [0.2, 0.3, 0.5], [0.0, 0.5, 0.5]] {
        let s = shade_at([1, 1, 1], bary, [0.0, 0.5, 0.0]);
        assert_eq!(s.color, [0.0, 1.0, 0.0], "{bary:?}");
        assert_eq!(s.weights, [1.0, 0.0, 0.0]);
    }
}

#[test]
fn the_higher_surface_wins_the_middle() {
    let s = shade_at([0, 1, 0], [0.3, 0.5, 0.2], [0.0, 0.0, 0.0]);
    // Level: 0.5 against 0.5 (the two corners of entry 0 add up).
    assert_eq!(s.weights[0], s.weights[1]);
    let s = shade_at([0, 1, 0], [0.3, 0.5, 0.2], [0.0, 1.0, 0.0]);
    assert_eq!(s.color, [0.0, 1.0, 0.0], "the higher one alone");
}

/// On the edge two triangles share, the corner across from it counts for
/// nothing, however high its surface is.
#[test]
fn neighbor_triangles_agree_on_their_edge() {
    for t in [0.0f32, 0.1, 0.35, 0.5, 0.8, 1.0] {
        let edge = [1.0 - t, t, 0.0];
        let a = shade_at([0, 1, 2], edge, [0.3, 0.6, 1.0]);
        let b = shade_at([0, 1, 0], edge, [0.3, 0.6, 1.0]);
        for k in 0..3 {
            assert!((a.color[k] - b.color[k]).abs() < 1e-6, "{t}: {a:?} {b:?}");
        }
    }
}

#[test]
fn the_nearest_plane_of_a_normal() {
    let p = [1.0, 2.0, 3.0];
    assert_eq!(nearest_plane(p, [0.1, 1.0, 0.2]), [1.0, 3.0]);
    assert_eq!(nearest_plane(p, [-1.0, 0.0, 0.2]), [3.0, -2.0]);
    assert_eq!(nearest_plane(p, [0.0, 0.1, -1.0]), [1.0, -2.0]);
}
