//! Golden-free PC pixel test of a material's `alpha_cutoff` (issue #398, ADR
//! 0085 §6): a hair-card-like textured quad authored in RON with bare
//! `alpha_cutoff: 0.6`, baked to TSCN v20 and drawn via `draw_nodes` as well
//! as through `resolve` + `DrawItem::draw_with`.

use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::scene::{NodeAccess, draw_nodes};
use trino_core::{
    BakedScene, Color, DynVertex, DynamicMesh, Mat34, ModelId, Renderer, SpriteId, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};
use trino_scene::{Entity, Library, MaterialDef, ModelComponent, Scene, bake, resolve};

/// Eight columns of alpha values spanning 0..=255.
const ALPHAS: [u8; 8] = [255, 0, 63, 64, 127, 128, 200, 254];
const GREEN: Color = Color::rgb(30, 200, 60);
const CLEAR: Color = Color::rgb(200, 150, 100);
const CARD_COLOR: [u8; 3] = [40, 90, 220];

fn card_tmdl() -> Vec<u8> {
    let n = Vec3::new(0.0, 0.0, -1.0);
    let v = [(-2.0, -2.0), (-2.0, 2.0), (2.0, 2.0), (2.0, -2.0)].map(|(x, y)| DynVertex {
        uv: Vec2::new(x * 0.25 + 0.5, 0.5 - y * 0.25),
        ..DynVertex::new(Vec3::new(x, y, 0.0), n, Color::WHITE)
    });
    let idx = [0u16, 1, 2, 0, 2, 3];
    let mesh = DynamicMesh {
        uvs: true,
        ..DynamicMesh::new(&v, &idx)
    };
    let mut b = vec![0; mesh.tmdl_len().unwrap()];
    mesh.write_tmdl(&mut b).unwrap();
    b
}

fn px(img: &[u8], w: u32, x: u32, y: u32) -> [u8; 3] {
    let i = ((y * w + x) * 4) as usize;
    [img[i], img[i + 1], img[i + 2]]
}

#[test]
fn a_material_alpha_cutoff_cuts_a_card_through_scene_and_tscn() {
    let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => {
            assert!(
                std::env::var("TRINO_REQUIRE_GPU").is_err(),
                "TRINO_REQUIRE_GPU set but headless GPU failed: {e}"
            );
            eprintln!("skipping GPU test: {e}");
            return;
        }
    };

    let card_model = ModelId::from_path("models/hair_card");
    let wall_model = ModelId::from_path("models/wall");
    let strip_sprite = SpriteId::from_path("sprites/hair_strip");
    r.upload_mesh(card_model, card_tmdl());
    r.upload_mesh(wall_model, card_tmdl());
    let strip: Vec<u8> = (0..8 * 4)
        .flat_map(|k| [CARD_COLOR[0], CARD_COLOR[1], CARD_COLOR[2], ALPHAS[k % 8]])
        .collect();
    r.upload_sprite(strip_sprite, 8, 4, &strip);

    // Author both materials in RON (hair_card uses bare `alpha_cutoff: 0.6`).
    let card_mat = MaterialDef::from_ron(
        r#"(
            version: 1,
            shading: Unlit,
            double_sided: true,
            texture: Some("sprites/hair_strip"),
            alpha_cutoff: 0.6,
        )"#,
    )
    .unwrap();
    let wall_mat = MaterialDef::from_ron(
        r#"(
            version: 1,
            tint: (30, 200, 60, 255),
            shading: Unlit,
        )"#,
    )
    .unwrap();
    let plain_strip_mat = MaterialDef::from_ron(
        r#"(
            version: 1,
            shading: Unlit,
            double_sided: true,
            texture: Some("sprites/hair_strip"),
        )"#,
    )
    .unwrap();
    assert!(card_mat.problems().is_empty());

    let mut lib = Library::default();
    lib.materials.insert("materials/hair_card".into(), card_mat);
    lib.materials.insert("materials/wall".into(), wall_mat);
    lib.materials
        .insert("materials/plain_strip".into(), plain_strip_mat);

    // Cutout card in the upper half (y=+1.1) and a sibling plain card in the
    // lower half (y=-1.1), both spanning x in [-2, +2] in front of a green wall
    // at z=+1. The sibling confirms `set_alpha_cutoff` resets to None.
    let mut scene = Scene::new("cutout_card");
    let mut card = Entity::new("card")
        .at([0.0, 1.1, 0.0])
        .with_model(ModelComponent {
            material: Some("materials/hair_card".into()),
            ..ModelComponent::new("models/hair_card")
        });
    card.transform.scale = [1.0, 0.45, 1.0];
    scene.entities.push(card);
    let mut wall = Entity::new("wall")
        .at([0.0, 0.0, 1.0])
        .with_model(ModelComponent {
            material: Some("materials/wall".into()),
            ..ModelComponent::new("models/wall")
        });
    wall.transform.scale = [4.0, 4.0, 1.0];
    scene.entities.push(wall);
    let mut sibling = Entity::new("sibling")
        .at([0.0, -1.1, 0.0])
        .with_model(ModelComponent {
            material: Some("materials/plain_strip".into()),
            ..ModelComponent::new("models/hair_card")
        });
    sibling.transform.scale = [1.0, 0.45, 1.0];
    scene.entities.push(sibling);

    let cam = Camera3 {
        eye: Vec3::new(0.0, 0.0, -5.0),
        target: Vec3::new(0.0, 0.0, 0.0),
        fov_y: 60f32.to_radians(),
        ..Camera3::DEFAULT
    };
    let (w, h) = r.internal_size();
    let project = |p: Vec3| -> (u32, u32) {
        let s = cam
            .world_to_screen(p, trino_core::Vec2::new(w as f32, h as f32))
            .unwrap();
        (s.x.round() as u32, s.y.round() as u32)
    };
    let col_x = |k: usize| -2.0 + (k as f32 + 0.5) * 0.5;
    let first_kept = trino_core::surface::alpha_cutoff_byte(0.6); // 153

    let (blob, warnings) = bake::to_tscn(&scene, &lib);
    assert!(warnings.is_empty(), "{warnings:?}");
    let baked = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
    let nodes: Vec<_> = baked.nodes().collect();
    let resolved = resolve(&scene, &lib, 0.0);

    for (label, use_tscn) in [("tscn/draw_nodes", true), ("resolve/draw_with", false)] {
        r.begin_frame(CLEAR);
        r.set_camera(&cam);
        r.set_light(&DEFAULT_LIGHT);
        if use_tscn {
            draw_nodes(&mut r, &nodes, &Mat34::IDENTITY, 0.0, cam.eye);
        } else {
            for item in &resolved.items {
                if let Some((id, _)) = item.model {
                    item.draw_with(&mut r, id, &item.matrix, &item.params, &NodeAccess::NONE);
                }
            }
        }
        r.end_frame();
        let img = r.read_offscreen();

        for (k, &a) in ALPHAS.iter().enumerate() {
            let (sx, sy) = project(Vec3::new(col_x(k), 1.1, 0.0));
            let got = px(&img, w, sx, sy);
            let is_wall = got == [GREEN.r, GREEN.g, GREEN.b];
            let expect_kept = a >= first_kept;
            assert_eq!(
                !is_wall, expect_kept,
                "{label}: column {k} (alpha {a}, cutoff byte {first_kept}) got {got:?}"
            );
            if expect_kept {
                // Kept texels are drawn opaque (blue card color, no green blend).
                assert!(
                    got[2] > 180 && got[1] < 120,
                    "{label}: kept column {k} (alpha {a}) blended instead of cutout: {got:?}"
                );
            }
        }

        // Sibling plain card has no alpha_cutoff: column 5 (alpha 128) must blend with green wall.
        let (sx, sy) = project(Vec3::new(col_x(5), -1.1, 0.0));
        let sib = px(&img, w, sx, sy);
        assert!(
            sib != [GREEN.r, GREEN.g, GREEN.b] && sib[1] > 120 && sib[2] > 100,
            "{label}: sibling card should blend at alpha=128 (cutoff must reset), got {sib:?}"
        );
    }
}
