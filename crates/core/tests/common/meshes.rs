//! Triangle-mesh fixtures shared by the physics tests: a `TCOL` blob from
//! vertices and triangles, and a bumpy terrain with a wall standing up.
#![allow(dead_code)]

use trino_core::Vec3;
use trino_core::physics::{tcol_bytes, write_tcol};

fn v(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

pub fn tcol(verts: &[Vec3], tris: &[[u16; 3]]) -> Vec<u8> {
    let mut out = vec![0u8; tcol_bytes(verts.len(), tris.len())];
    let mut order = vec![0u32; tris.len()];
    let n = write_tcol(verts, tris, &mut order, &mut out).unwrap();
    out.truncate(n);
    out
}

/// A bumpy 12×12 terrain (288 triangles) with a few walls standing up.
pub fn terrain() -> Vec<u8> {
    let mut verts = Vec::new();
    let mut tris = Vec::new();
    let n = 13;
    for z in 0..n {
        for x in 0..n {
            let (fx, fz) = (x as f32 - 6.0, z as f32 - 6.0);
            let y = 0.4 * (fx * 0.9).sin() * (fz * 0.7).cos() + if x == 6 { 1.5 } else { 0.0 };
            verts.push(v(fx, y, fz));
        }
    }
    for z in 0..n - 1 {
        for x in 0..n - 1 {
            let i = (z * n + x) as u16;
            let n16 = n as u16;
            tris.push([i, i + n16, i + 1]);
            tris.push([i + 1, i + n16, i + n16 + 1]);
        }
    }
    tcol(&verts, &tris)
}
