//! Synthetic skinned rigs: a column on a chain of joints, for tests, the
//! cost benchmark and demos of the skeleton tier (issue #178, ADR 0054).
//!
//! The column is the same geometry whatever the joint count, so a rig of 65
//! joints and the same column reduced to 32 differ only in what skinning
//! has to do: [`chain`] is how the engine measures what the wide tier costs.

use crate::model::{ClipData, JointData, MeshData, SkeletonData, Trs};

/// How many weights per vertex a [`chain`] binds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Binding {
    /// Each vertex follows its nearest joint (the console's rigid limb).
    Rigid,
    /// A linear blend of the two joints around the vertex (`SKW2`).
    Two,
    /// A cubic B-spline over the four joints around it (`SKW4`).
    Four,
}

/// A column of `rings` rows of `sides` vertices, `height` tall along +Y, on
/// a chain of `joints` joints (each the child of the one below, one
/// `height / (joints - 1)` apart), bound as `binding` says, with one
/// looping clip, `sway`, that rolls the chain into a wave (`frames` frames
/// at 20 fps). Joint names are `j0`, `j1`, ...
pub fn chain(
    joints: usize,
    rings: usize,
    sides: usize,
    height: f32,
    binding: Binding,
    frames: usize,
) -> MeshData {
    assert!(joints >= 2 && rings >= 2 && sides >= 3 && frames >= 2);
    let step = height / (joints - 1) as f32;
    let mut data = MeshData::default();
    let mut joint_of_vertex = Vec::new();
    let radius = 0.25f32;
    // Per vertex: (nearest joint, the extras and their weights).
    for r in 0..rings {
        let y = height * r as f32 / (rings - 1) as f32;
        let at = y / step; // in joint units
        let base = (at.floor() as usize).min(joints - 2);
        let f = at - base as f32;
        for s in 0..sides {
            let a = s as f32 / sides as f32 * std::f32::consts::TAU;
            let (x, z) = (a.cos() * radius, a.sin() * radius);
            data.positions.push([x, y, z]);
            data.normals.push([a.cos(), 0.0, a.sin()]);
            let shade = 140 + ((r + s) % 4) as u8 * 20;
            data.colors.push([shade, 170, 220, 255]);
            // Joint weights `(joint, weight)` around the vertex.
            let w: Vec<(usize, f32)> = match binding {
                Binding::Rigid => vec![(if f < 0.5 { base } else { base + 1 }, 1.0)],
                Binding::Two => vec![(base, 1.0 - f), (base + 1, f)],
                Binding::Four => {
                    // Uniform cubic B-spline basis over base-1 ..= base+2.
                    let (f2, f3) = (f * f, f * f * f);
                    let b = [
                        (1.0 - f).powi(3) / 6.0,
                        (3.0 * f3 - 6.0 * f2 + 4.0) / 6.0,
                        (-3.0 * f3 + 3.0 * f2 + 3.0 * f + 1.0) / 6.0,
                        f3 / 6.0,
                    ];
                    (0..4)
                        .map(|k| (base as isize + k as isize - 1, b[k]))
                        .map(|(j, w)| (j.clamp(0, joints as isize - 1) as usize, w))
                        .collect()
                }
            };
            // The heaviest is the skeleton's own joint; the rest go to the
            // extras (`SKW2` / `SKW4`).
            let mut order: Vec<usize> = (0..w.len()).collect();
            order.sort_by(|&a, &b| w[b].1.total_cmp(&w[a].1));
            joint_of_vertex.push(w[order[0]].0 as u8);
            let total: f32 = w.iter().map(|x| x.1).sum();
            match binding {
                Binding::Rigid => {}
                Binding::Two => {
                    let (j2, w2) = w[order[1]];
                    data.blend
                        .push([j2 as u8, (w2 / total * 255.0).round() as u8]);
                }
                Binding::Four => {
                    let mut rec = [0u8; 6];
                    for (slot, &o) in order[1..].iter().enumerate() {
                        rec[slot] = w[o].0 as u8;
                        rec[3 + slot] = (w[o].1 / total * 255.0).round() as u8;
                    }
                    data.wide.push(rec);
                }
            }
        }
    }
    for r in 0..rings - 1 {
        for s in 0..sides {
            let (a, b) = (r * sides + s, r * sides + (s + 1) % sides);
            let (c, d) = (a + sides, b + sides);
            data.indices.extend([a, c, b, b, c, d].map(|i| i as u32));
        }
    }
    // The chain: joint j sits at (0, j * step, 0).
    let joint_data: Vec<JointData> = (0..joints)
        .map(|j| JointData {
            parent: j as i32 - 1,
            inverse_bind: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, -(j as f32) * step],
                [0.0, 0.0, 1.0, 0.0],
            ],
            rest: Trs {
                t: [0.0, if j == 0 { 0.0 } else { step }, 0.0],
                r: [0.0, 0.0, 0.0, 1.0],
                s: [1.0, 1.0, 1.0],
            },
        })
        .collect();
    // `sway`: each joint rolls about Z, the roll running up the chain.
    let fps = 20.0;
    let bend = 0.5 / (joints as f32 / 8.0).max(1.0);
    let clip_frames = (0..frames)
        .map(|f| {
            let phase = f as f32 / (frames - 1) as f32 * std::f32::consts::TAU;
            (0..joints)
                .map(|j| {
                    let angle = bend * (phase - j as f32 * 0.35).sin();
                    let (sn, cs) = (angle * 0.5).sin_cos();
                    Trs {
                        t: joint_data[j].rest.t,
                        r: [0.0, 0.0, sn, cs],
                        s: [1.0, 1.0, 1.0],
                    }
                })
                .collect()
        })
        .collect();
    data.joint_names = (0..joints).map(|j| format!("j{j}")).collect();
    data.skeleton = Some(SkeletonData {
        joint_of_vertex,
        joints: joint_data,
        clips: vec![ClipData {
            name: "sway".into(),
            fps,
            looping: true,
            frames: clip_frames,
            ..ClipData::default()
        }],
    });
    data
}
