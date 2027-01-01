//! A character walking the whole street rests on the surface that is drawn
//! (issue #375: collision and picture within 2 cm).
//!
//! The drawn surface is read from the two masters the street draws its floor
//! with, not from the collision mesh cut from them. The body is a box, so on a
//! slope it rests on the highest point under its footprint: that point is what
//! its bottom is held to.

use std::path::PathBuf;

use old_street::{Sim, bot::toward, ground};
use trino_asset_pipeline::collision::load_triangles_with;
use trino_core::physics::V3;
use trino_core::{InputState, Vec3};

const DT: f32 = 1.0 / 60.0;
const TOLERANCE: f32 = 0.02;
/// The street between its two end walls.
const FROM: f32 = -13.5;
const TO: f32 = 12.6;

/// The triangles of the drawn cobbles and the ground beside them.
fn drawn() -> Vec<[Vec3; 3]> {
    let models =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/shared/models/old_street");
    let mut out = Vec::new();
    for name in ["street_cobbles.glb", "street_ground.glb"] {
        // The manifest's `mirror_x`.
        let (positions, triangles) = load_triangles_with(&models.join(name), true).unwrap();
        out.extend(triangles.iter().map(|t| {
            t.map(|i| {
                let [x, y, z] = positions[i as usize];
                Vec3::new(x, y, z)
            })
        }));
    }
    out
}

/// The highest drawn floor at (x, z) that is no higher than `up_to`.
fn height(floor: &[[Vec3; 3]], x: f32, z: f32, up_to: f32) -> Option<f32> {
    floor
        .iter()
        .filter_map(|[a, b, c]| {
            let d = (b.z - c.z) * (a.x - c.x) + (c.x - b.x) * (a.z - c.z);
            if d.abs() < 1e-9 {
                return None;
            }
            let u = ((b.z - c.z) * (x - c.x) + (c.x - b.x) * (z - c.z)) / d;
            let v = ((c.z - a.z) * (x - c.x) + (a.x - c.x) * (z - c.z)) / d;
            let w = 1.0 - u - v;
            (u >= -1e-5 && v >= -1e-5 && w >= -1e-5).then_some(u * a.y + v * b.y + w * c.y)
        })
        .filter(|&y| y <= up_to)
        .reduce(f32::max)
}

#[test]
fn a_walk_of_the_whole_street_rests_on_what_is_drawn() {
    let floor = drawn();
    let mesh = ground();
    // Down the middle and on either side of it, there and back.
    for (lane, from, to) in [(0.0, FROM, TO), (-1.2, TO, FROM), (1.0, FROM, 5.5)] {
        let mut sim = Sim::new();
        let start = height(&floor, lane, from, 10.0).unwrap();
        sim.body.pos = V3::new(lane, start + sim.body.cfg.half.y + 0.05, from);
        let (mut worst, mut at, mut arrived) = (0.0f32, Vec3::ZERO, false);
        for frame in 0..1200 {
            let (stick, there) = toward(&sim, lane, to);
            if there {
                arrived = true;
                break;
            }
            let mut input = InputState::default();
            input.stick = stick;
            sim.update(&input, DT, &mesh);
            // The first moments are the drop onto the street.
            if frame < 30 {
                continue;
            }
            let feet = sim.feet();
            let half = Vec3::from(sim.body.cfg.half);
            let mut top = f32::MIN;
            for i in 0..=4 {
                for j in 0..=4 {
                    let x = feet.x + half.x * (i as f32 / 2.0 - 1.0);
                    let z = feet.z + half.z * (j as f32 / 2.0 - 1.0);
                    if let Some(y) = height(&floor, x, z, feet.y + 0.3) {
                        top = top.max(y);
                    }
                }
            }
            assert!(top > f32::MIN, "nothing drawn under {feet:?}");
            if (feet.y - top).abs() > worst {
                (worst, at) = ((feet.y - top).abs(), feet);
            }
        }
        assert!(
            arrived,
            "lane {lane}: stopped at {:?} on the way to z {to}",
            sim.feet()
        );
        println!("lane {lane}: at most {worst:.4} m off the drawn surface, at {at:?}");
        assert!(
            worst <= TOLERANCE,
            "lane {lane}: {worst} m off the drawn surface at {at:?}"
        );
    }
}
