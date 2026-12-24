//! The consoles draw an emissive strength and a metal as if they were not
//! there (issue #186, ADR 0065): the software T&L, the memo and the rules
//! that pick the RSP and the PICA200 answer the same with and without them.

mod common;

use common::*;
use trino_core::memo::MemoKey;
use trino_core::render3d::{self, Camera3, DEFAULT_LIGHT, Mesh, TnlContext};
use trino_core::{Color, EmissiveStrength, Mat34, ModelParams};

#[test]
fn the_consoles_paths_do_not_see_the_fields() {
    let blob = bounded_cube();
    let mesh = Mesh::from_tmdl(&blob).unwrap();
    let camera = Camera3::default();
    let ctx = TnlContext::new(&camera, &DEFAULT_LIGHT, SCREEN);
    let at = Mat34::IDENTITY;
    for (emissive, gloss) in [
        (Color::BLACK, 0),
        (Color::rgb(90, 40, 10), 0),
        (Color::BLACK, 80),
    ] {
        let plain = ModelParams {
            emissive,
            gloss,
            ..ModelParams::DEFAULT
        };
        let set = ModelParams {
            emissive_strength: EmissiveStrength::MAX,
            metal: 255,
            ..plain
        };
        let tris = |p: &ModelParams| {
            let mut out = Vec::new();
            render3d::tessellate(&mesh, &at, &camera, &DEFAULT_LIGHT, p, SCREEN, &mut |t| {
                out.push(format!("{t:?}"))
            });
            out
        };
        let drawn = tris(&plain);
        assert!(!drawn.is_empty());
        assert_eq!(drawn, tris(&set));
        assert_eq!(
            MemoKey::new(1, 0, &at, &plain),
            MemoKey::new(1, 0, &at, &set)
        );
        assert_eq!(
            render3d::rsp_eligible(&ctx, &mesh, &at, &plain),
            render3d::rsp_eligible(&ctx, &mesh, &at, &set)
        );
        assert_eq!(
            render3d::gpu_check(&ctx, &mesh, &at, &plain).map(|d| format!("{d:?}")),
            render3d::gpu_check(&ctx, &mesh, &at, &set).map(|d| format!("{d:?}"))
        );
    }
}
