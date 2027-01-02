//! TMDL `SUBM` (issue #177, ADR 0059): several materials per model. The
//! section's validation, `Mesh::with_submesh`, the layout round trip,
//! `ModelParams::only_submesh`, and `Renderer::draw_model_submeshes`.

mod common;

use common::*;
use trino_core::render3d::{Mesh, MeshError, RspReject, TnlContext, rsp_check, tessellate};
use trino_core::scene::{NODE_SURFACES_BYTES, SubmeshSurfaces, node_surfaces};
use trino_core::{
    Blend, Camera3, Color, DetailTexture, EmissiveStrength, Light, Mat34, Material, ModelId,
    ModelParams, NO_MATERIAL, Renderer, Shading, SpriteId, SubmeshSurface, TexFilter, Vec2, Vec3,
};

/// One `SUBM` record: first index, index count, texture, glTF material,
/// flags, sphere.
fn record(first: u32, n: u32, texture: u32, material: u32, opaque: bool, radius: f32) -> Vec<u8> {
    let mut r = Vec::new();
    for w in [first, n, texture, material, opaque as u32] {
        r.extend_from_slice(&w.to_le_bytes());
    }
    f32s(&mut r, &[0.0, 0.25, 0.0, radius]);
    r
}

fn subm(records: &[Vec<u8>]) -> Vec<u8> {
    let mut b = (records.len() as u32).to_le_bytes().to_vec();
    for r in records {
        b.extend_from_slice(r);
    }
    b
}

/// The unit cube (36 indices) split into its first three faces and the
/// other three, with textures 11 and 22 and glTF materials 0 and 3.
fn two_material_cube() -> Vec<u8> {
    let mut blob = cube_tmdl();
    section(
        &mut blob,
        b"SUBM",
        &subm(&[
            record(0, 18, 11, 0, true, 0.5),
            record(18, 18, 22, 3, true, 0.6),
        ]),
    );
    blob
}

/// `TRINO_WRITE_SEED=<dir>` writes the fuzz seed `tmdl` starts from (a
/// model with two submeshes): `fuzz/seeds/tmdl/submeshes_two`.
#[test]
fn the_fuzz_seed_is_the_two_material_cube() {
    let blob = two_material_cube();
    if let Ok(dir) = std::env::var("TRINO_WRITE_SEED") {
        std::fs::write(std::path::PathBuf::from(dir).join("submeshes_two"), &blob).unwrap();
        return;
    }
    let committed = std::fs::read(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../fuzz/seeds/tmdl/submeshes_two"),
    )
    .unwrap();
    assert!(committed == blob, "fuzz/seeds/tmdl/submeshes_two is stale");
}

fn rejects(records: &[Vec<u8>]) -> bool {
    let mut blob = cube_tmdl();
    section(&mut blob, b"SUBM", &subm(records));
    matches!(Mesh::from_tmdl(&blob), Err(MeshError::BadSection))
}

#[test]
fn subm_section_lists_the_ranges() {
    let blob = two_material_cube();
    let m = Mesh::from_tmdl(&blob).unwrap();
    assert_eq!(m.submesh_count(), 2);
    assert_eq!(m.submesh_draws(), 2);
    let a = m.submesh(0).unwrap();
    assert_eq!((a.first_index, a.index_count), (0, 18));
    assert_eq!((a.texture, a.material), (Some(SpriteId(11)), 0));
    assert!(a.opaque);
    assert_eq!(a.bounds, (Vec3::new(0.0, 0.25, 0.0), 0.5));
    let b = m.submesh(1).unwrap();
    assert_eq!((b.first_index, b.index_count), (18, 18));
    assert_eq!((b.texture, b.material), (Some(SpriteId(22)), 3));
    assert_eq!(b.triangles(), 6);
    assert!(m.submesh(2).is_none());

    // A model without the section is one batch.
    let plain = cube_tmdl();
    let p = Mesh::from_tmdl(&plain).unwrap();
    assert_eq!((p.submesh_count(), p.submesh_draws()), (0, 1));
    assert!(p.submesh(0).is_none());
}

#[test]
fn a_texture_of_zero_and_no_material_are_not_values() {
    let mut blob = cube_tmdl();
    section(
        &mut blob,
        b"SUBM",
        &subm(&[
            record(0, 18, 0, NO_MATERIAL, true, 0.5),
            record(18, 18, 0, NO_MATERIAL, true, 0.5),
        ]),
    );
    let m = Mesh::from_tmdl(&blob).unwrap();
    assert_eq!(m.submesh(0).unwrap().texture, None);
    assert_eq!(m.submesh(1).unwrap().material, NO_MATERIAL);
}

#[test]
fn subm_validation_refuses_every_damaged_section() {
    let ok = record(0, 18, 1, 0, true, 0.5);
    let ok2 = record(18, 18, 1, 1, true, 0.5);
    assert!(!rejects(&[ok.clone(), ok2.clone()]));
    // No submeshes, or more than a model can have.
    assert!(rejects(&[]));
    let many: Vec<Vec<u8>> = (0..9).map(|i| record(i * 3, 3, 1, i, true, 0.5)).collect();
    assert!(rejects(&many));
    let eight: Vec<Vec<u8>> = (0..8).map(|i| record(i * 3, 3, 1, i, true, 0.5)).collect();
    assert!(!rejects(&eight));
    // Empty, past the indices, not whole triangles, not triangle aligned.
    assert!(rejects(&[record(0, 0, 1, 0, true, 0.5)]));
    assert!(rejects(&[record(30, 12, 1, 0, true, 0.5)]));
    assert!(rejects(&[record(0, 17, 1, 0, true, 0.5)]));
    assert!(rejects(&[record(1, 18, 1, 0, true, 0.5)]));
    // Out of order and overlapping.
    assert!(rejects(&[ok2.clone(), ok.clone()]));
    assert!(rejects(&[
        record(0, 18, 1, 0, true, 0.5),
        record(15, 12, 1, 1, true, 0.5)
    ]));
    // A sphere that is not one.
    assert!(rejects(&[record(0, 18, 1, 0, true, f32::NAN)]));
    assert!(rejects(&[record(0, 18, 1, 0, true, -1.0)]));
    // The opacity bit says what the colors say (the cube is opaque).
    assert!(rejects(&[record(0, 18, 1, 0, false, 0.5)]));
    // A body that ends inside a record, or before its count.
    let mut blob = cube_tmdl();
    section(&mut blob, b"SUBM", &subm(std::slice::from_ref(&ok))[..20]);
    assert_eq!(Mesh::from_tmdl(&blob).unwrap_err(), MeshError::BadSection);
    let mut blob = cube_tmdl();
    section(&mut blob, b"SUBM", &[1, 0]);
    assert_eq!(Mesh::from_tmdl(&blob).unwrap_err(), MeshError::BadSection);
}

#[test]
fn a_translucent_range_says_so_and_does_not_spoil_the_others() {
    // Face 5 (the last) is translucent: only the second range is.
    let faces: Vec<(Vec3, [u8; 4])> = CUBE_FACES
        .iter()
        .enumerate()
        .map(|(i, (n, c))| (*n, if i == 5 { [c[0], c[1], c[2], 120] } else { *c }))
        .collect();
    let mut blob = faces_tmdl(&faces, 1.0);
    section(
        &mut blob,
        b"SUBM",
        &subm(&[
            record(0, 18, 1, 0, true, 0.5),
            record(18, 18, 2, 1, false, 0.5),
        ]),
    );
    let m = Mesh::from_tmdl(&blob).unwrap();
    assert!(!m.opaque_colors(), "the whole mesh is not opaque");
    assert!(m.with_submesh(1).opaque_colors());
    assert!(!m.with_submesh(2).opaque_colors());
}

#[test]
fn with_submesh_narrows_the_indices_and_keeps_the_vertices() {
    let blob = two_material_cube();
    let m = Mesh::from_tmdl(&blob).unwrap();
    let whole = m.with_submesh(0);
    assert_eq!(whole.index_count, 36);
    let a = m.with_submesh(1);
    let b = m.with_submesh(2);
    assert_eq!((a.index_count, b.index_count), (18, 18));
    assert_eq!(a.vertex_count, 24, "vertices are shared, not copied");
    assert_eq!(a.index(0), m.index(0));
    assert_eq!(b.index(0), m.index(18));
    assert_eq!(b.index(17), m.index(35));
    // Its own texture and bounds.
    assert_eq!(a.default_texture(), Some(SpriteId(11)));
    assert_eq!(b.default_texture(), Some(SpriteId(22)));
    assert_eq!(b.bounds(), Some((Vec3::new(0.0, 0.25, 0.0), 0.6)));
    // Past the last: nothing, never the whole mesh again.
    let none = m.with_submesh(3);
    assert_eq!(none.index_count, 0);
    assert_eq!(m.with_submesh(200).index_count, 0);
    // A model without SUBM: 0 and 1 are all of it, 2 and up nothing.
    let plain = cube_tmdl();
    let p = Mesh::from_tmdl(&plain).unwrap();
    assert_eq!(p.with_submesh(0).index_count, 36);
    assert_eq!(p.with_submesh(1).index_count, 36);
    assert_eq!(p.with_submesh(2).index_count, 0);
}

#[test]
fn the_ranges_tessellate_to_the_whole_models_triangles() {
    use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
    let blob = two_material_cube();
    let m = Mesh::from_tmdl(&blob).unwrap();
    let cam = Camera3 {
        eye: Vec3::new(1.5, 2.0, -4.0),
        target: Vec3::ZERO,
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    };
    let emitted = |mesh: &Mesh, params: &ModelParams| {
        let mut tris = 0;
        tessellate(
            mesh,
            &Mat34::IDENTITY,
            &cam,
            &DEFAULT_LIGHT,
            params,
            trino_core::Vec2::new(320.0, 240.0),
            &mut |_| tris += 1,
        );
        tris
    };
    let whole = emitted(&m, &ModelParams::DEFAULT);
    let a = emitted(&m.with_submesh(1), &ModelParams::DEFAULT.only_submesh(0));
    let b = emitted(&m.with_submesh(2), &ModelParams::DEFAULT.only_submesh(1));
    assert!(whole > 0);
    assert_eq!(a + b, whole, "two batches draw what one did");
}

#[test]
fn the_layout_round_trips_the_ranges() {
    let blob = two_material_cube();
    let m = Mesh::from_tmdl(&blob).unwrap();
    let layout = m.layout(&blob);
    assert_eq!(layout.submesh_count(), 2);
    assert_eq!(layout.submesh_slot(0), 0);
    assert_eq!(layout.submesh_slot(2), 2);
    let again = Mesh::from_layout(&blob, &layout);
    assert_eq!(again.submesh_count(), 2);
    assert_eq!(again.submesh(1).unwrap().first_index, 18);
    assert_eq!(again.with_submesh(2).index_count, 18);
    // A model without ranges keeps slot 0 whatever the draw selects.
    let plain = cube_tmdl();
    let l = Mesh::from_tmdl(&plain).unwrap().layout(&plain);
    assert_eq!(
        (l.submesh_count(), l.submesh_slot(1), l.submesh_slot(5)),
        (0, 0, 0)
    );
}

#[test]
fn only_submesh_is_one_based_and_default_is_all() {
    assert_eq!(ModelParams::DEFAULT.submesh, 0);
    assert_eq!(ModelParams::DEFAULT.only_submesh(0).submesh, 1);
    assert_eq!(ModelParams::DEFAULT.only_submesh(6).submesh, 7);
    // Saturates instead of wrapping into "all".
    assert_eq!(ModelParams::DEFAULT.only_submesh(300).submesh, u8::MAX);
}

/// A backend that only records `draw_model` calls: the provided
/// `draw_model_submeshes` must reach it as one draw per surface.
#[derive(Default)]
struct Log(Vec<ModelParams>);

impl Renderer for Log {
    fn caps(&self) -> &trino_core::Caps {
        &trino_core::Caps::N64
    }
    fn begin_frame(&mut self, _: Color) {}
    fn draw_sprite(&mut self, _: SpriteId, _: trino_core::Vec2, _: &trino_core::SpriteParams) {}
    fn draw_model(
        &mut self,
        _: ModelId,
        _: &trino_core::Transform3,
        _: Material,
        params: &ModelParams,
    ) {
        self.0.push(*params);
    }
    fn end_frame(&mut self) {}
}

fn surface(tint: Color, texture: u32) -> SubmeshSurface {
    SubmeshSurface {
        tint,
        texture: Some(SpriteId(texture)),
        ..SubmeshSurface::of(&ModelParams::DEFAULT)
    }
}

#[test]
fn draw_model_submeshes_draws_one_batch_per_surface() {
    let mut log = Log::default();
    let base = ModelParams {
        shadow: trino_core::ShadowCast::Mesh,
        emissive: Color::rgb(1, 2, 3),
        ..ModelParams::DEFAULT
    };
    let red = surface(Color::rgb(255, 0, 0), 5);
    let blue = surface(Color::rgb(0, 0, 255), 6);
    log.draw_model_submeshes(
        ModelId(1),
        &Mat34::IDENTITY,
        Material::VertexLit,
        &base,
        &[red, blue],
    );
    assert_eq!(log.0.len(), 2);
    assert_eq!((log.0[0].submesh, log.0[1].submesh), (1, 2));
    assert_eq!(log.0[0].tint, Color::rgb(255, 0, 0));
    assert_eq!(log.0[1].texture, Some(SpriteId(6)));
    // The shadow is the whole model's: cast by the first batch only.
    assert!(log.0[0].shadow.casts());
    assert!(!log.0[1].shadow.casts());
    // What a surface does not carry stays the call's.
    assert_eq!(log.0[1].emissive, red.emissive);
    assert_eq!(log.0[1].gloss, base.gloss);

    // No surfaces: one plain draw of everything.
    let mut log = Log::default();
    log.draw_model_submeshes(
        ModelId(1),
        &Mat34::IDENTITY,
        Material::VertexLit,
        &base,
        &[],
    );
    assert_eq!(log.0.len(), 1);
    assert_eq!(log.0[0].submesh, 0);
}

#[test]
fn a_surface_block_round_trips_every_field() {
    let a = SubmeshSurface {
        tint: Color::rgba(10, 20, 30, 200),
        emissive: Color::rgba(1, 2, 3, 255),
        shading: Shading::Flat,
        double_sided: true,
        texture: Some(SpriteId(0xDEAD_BEEF)),
        gloss: 77,
        filter: TexFilter::Point,
        detail: Some(DetailTexture::new(SpriteId(9), 3)),
        blend: Blend::Add,
        emissive_strength: EmissiveStrength::new(4.0),
        metal: 0xA5,
        flags: trino_core::DrawFlags::DECAL.with(trino_core::DrawFlags::CLAMP),
        // (An id is a renderer's own: a block names a set of the scene's.)
        layers: trino_core::LayersId::NONE,
    };
    let b = SubmeshSurface::of(&ModelParams::DEFAULT);
    let block = node_surfaces(&[a, b]);
    assert_eq!(block.len(), NODE_SURFACES_BYTES);
    let set = SubmeshSurfaces::decode(&block);
    assert_eq!(set.as_slice(), &[a, b]);
    // A block that says no surfaces, or too many, decodes to none.
    let mut bad = block;
    bad[0] = 0;
    assert!(SubmeshSurfaces::decode(&bad).as_slice().is_empty());
    bad[0] = 9;
    assert!(SubmeshSurfaces::decode(&bad).as_slice().is_empty());
    // More surfaces than a model can have are cut, not wrapped.
    let nine = [b; 9];
    assert_eq!(
        SubmeshSurfaces::decode(&node_surfaces(&nine))
            .as_slice()
            .len(),
        8
    );
}

/// A submesh's draw is held to the RSP's band by its own vertices: another
/// submesh's behind the camera must not send it to the CPU (the old street's
/// houses, `docs/OLD_STREET.md`).
#[test]
fn a_submeshs_band_check_reads_its_own_vertices_only() {
    let quad = |z: f32| {
        [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)].map(|(x, y)| Vec3::new(x, y, z))
    };
    // In front of the camera, and far behind it.
    let positions = [quad(0.0), quad(20.0)].concat();
    let mut blob = common::tmdl(
        &positions,
        &[Vec3::new(0.0, 0.0, 1.0); 8],
        &[[255; 4]; 8],
        &[0, 1, 2, 0, 2, 3, 4, 5, 6, 4, 6, 7],
    );
    // Spheres wide enough to cross the near plane, so the vertices decide.
    let records = [
        record(0, 6, 0, 0, true, 30.0),
        record(6, 6, 0, 1, true, 30.0),
    ];
    section(&mut blob, b"SUBM", &subm(&records));
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    let camera = Camera3 {
        eye: Vec3::new(0.0, 0.0, 5.0),
        target: Vec3::ZERO,
        ..Camera3::DEFAULT
    };
    let ctx = TnlContext::new(&camera, &Light::DEFAULT, Vec2::new(320.0, 240.0));
    let check = |sel: u8| {
        rsp_check(
            &ctx,
            &mesh.with_submesh(sel),
            &Mat34::IDENTITY,
            &ModelParams::DEFAULT,
        )
        .err()
    };
    assert_eq!(check(1), None, "its own four vertices are in view");
    assert_eq!(check(2), Some(RspReject::NearPlane));
}
