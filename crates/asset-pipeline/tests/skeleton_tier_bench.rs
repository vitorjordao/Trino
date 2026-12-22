//! What the PC and Web skeleton tier costs (issue #178, ADR 0054): the same
//! column of geometry on a chain of 32 joints (the console's limit) and on
//! 65, with the weights the tier adds. Pose time (one `Mesh::pose`) and CPU
//! T&L draw time (`tessellate`, which poses and skins every vertex); the GPU
//! path does the same work in `shaders_tnl.wgsl` and is measured next to the
//! oracle in `crates/platform-pc/tests/gpu_tnl.rs`.
//!
//! ```sh
//! cargo test --release -p trino-asset-pipeline --test skeleton_tier_bench -- --ignored --nocapture
//! ```

use std::time::Instant;

use trino_asset_pipeline::SkinBudget;
use trino_asset_pipeline::rig::{Binding, chain};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT, Mesh, POSE_JOINTS};
use trino_core::{AnimRef, ClipId, Mat34, ModelParams, Vec2};

fn mesh(joints: usize, binding: Binding) -> Vec<u8> {
    let mut data = chain(joints, 120, 12, 10.0, binding, 20);
    data.budget = Some(SkinBudget::WIDE);
    data.encode().unwrap()
}

/// Microseconds per call over `calls` calls.
fn micros(calls: u32, mut f: impl FnMut()) -> f64 {
    let t = Instant::now();
    for _ in 0..calls {
        f();
    }
    t.elapsed().as_secs_f64() * 1e6 / calls as f64
}

/// One round on one mesh: (pose us, draw us, triangles drawn).
fn round(mesh: &Mesh, k: &mut u32) -> (f64, f64, usize) {
    let clip = ClipId::from_name("sway");
    let mut out = [Mat34::IDENTITY; POSE_JOINTS];
    let pose = micros(4000, || {
        *k += 1;
        let t = (*k % 40) as f32 * 0.05;
        std::hint::black_box(mesh.pose(Some(AnimRef::new(clip, t)), &mut out));
    });
    let camera = Camera3::default();
    let mut tris = 0;
    let draw = micros(300, || {
        *k += 1;
        let params = ModelParams {
            anim: Some(AnimRef::new(clip, (*k % 40) as f32 * 0.05)),
            ..ModelParams::DEFAULT
        };
        let mut n = 0;
        trino_core::render3d::tessellate(
            mesh,
            &Mat34::IDENTITY,
            &camera,
            &DEFAULT_LIGHT,
            &params,
            Vec2::new(320.0, 240.0),
            &mut |_| n += 1,
        );
        tris = n;
    });
    (pose, draw, tris)
}

#[test]
#[ignore = "benchmark: run with --release --ignored --nocapture"]
fn wide_skeleton_pose_and_draw_cost() {
    let cases = [
        ("32 joints, 2 weights (the console tier)", 32, Binding::Two),
        ("32 joints, 4 weights", 32, Binding::Four),
        ("65 joints, rigid", 65, Binding::Rigid),
        ("65 joints, 2 weights", 65, Binding::Two),
        ("65 joints, 4 weights (the new tier)", 65, Binding::Four),
    ];
    let blobs: Vec<Vec<u8>> = cases.iter().map(|c| mesh(c.1, c.2)).collect();
    let meshes: Vec<Mesh> = blobs.iter().map(|b| Mesh::from_tmdl(b).unwrap()).collect();
    // The cases take turns in every round and each keeps its best, so a
    // busy machine slows them all alike instead of one.
    let mut best = vec![(f64::MAX, f64::MAX, 0usize); cases.len()];
    let mut k = 0;
    for _ in 0..25 {
        for (m, b) in meshes.iter().zip(best.iter_mut()) {
            let (pose, draw, tris) = round(m, &mut k);
            *b = (b.0.min(pose), b.1.min(draw), tris);
        }
    }
    println!("same column, 1440 vertices, host CPU, best of 25 interleaved rounds");
    let (bp, bd, _) = best[0];
    for ((name, ..), (pose, draw, tris)) in cases.iter().zip(&best) {
        println!(
            "{name:<42} pose {pose:7.2} us ({:+4.0}%)   draw {draw:8.1} us ({:+4.0}%)   {tris} tris",
            (pose / bp - 1.0) * 100.0,
            (draw / bd - 1.0) * 100.0
        );
    }
}
