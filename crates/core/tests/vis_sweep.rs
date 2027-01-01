//! Levels without an exterior, a shut door or a turned cell see what they saw
//! before issue #377: a sweep of cameras over many levels, its masks pinned
//! from the code as it was before.

use trino_core::math::{Vec2, Vec3};
use trino_core::{Camera3, Cells, VisVolume};

/// A small deterministic generator, so the levels never change.
struct Dice(u64);

impl Dice {
    fn next(&mut self, n: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        ((self.0 >> 33) as u32) % n
    }

    /// A length in quarters of a metre.
    fn quarters(&mut self, from: i32, to: i32) -> f32 {
        (from + self.next((to - from) as u32) as i32) as f32 * 0.25
    }
}

fn level(d: &mut Dice) -> Cells<16> {
    // Rooms on a 4 m grid, some overlapping, joined by doorways between
    // neighbours (and a few that join rooms at random).
    let mut volumes = Vec::new();
    let rooms = 2 + d.next(7);
    let mut centers = Vec::new();
    for i in 0..rooms {
        let center = Vec3::new(i as f32 * 4.0 + d.quarters(-2, 3), 1.5, d.quarters(-8, 9));
        let half = Vec3::new(d.quarters(6, 11), 1.5, d.quarters(6, 17));
        centers.push(center);
        volumes.push((center, VisVolume::Cell { half }));
    }
    for _ in 0..rooms + d.next(4) {
        let a = d.next(rooms);
        let b = if d.next(4) == 0 {
            d.next(rooms)
        } else {
            (a + 1) % rooms
        };
        let mid = (centers[a as usize] + centers[b as usize]) * 0.5;
        let at = Vec3::new(mid.x, 1.0, mid.z + d.quarters(-4, 5));
        let half = Vec3::new(0.125, d.quarters(2, 5), d.quarters(1, 6));
        volumes.push((
            at,
            VisVolume::Portal {
                half,
                a: a as u8,
                b: b as u8,
            },
        ));
    }
    Cells::from_volumes(volumes)
}

fn mix(hash: &mut u64, value: u64) {
    for byte in value.to_le_bytes() {
        *hash ^= byte as u64;
        *hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
}

#[test]
fn levels_without_doors_or_turned_cells_see_what_they_saw() {
    let mut d = Dice(377);
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut seen = [0u32; 3];
    let screen = Vec2::new(320.0, 240.0);
    for _ in 0..400 {
        let cells = level(&mut d);
        for _ in 0..60 {
            let eye = Vec3::new(d.quarters(-8, 130), d.quarters(1, 13), d.quarters(-20, 21));
            let target = Vec3::new(
                d.quarters(-40, 160),
                d.quarters(-4, 20),
                d.quarters(-60, 61),
            );
            let camera = Camera3 {
                eye,
                target,
                fov_y: 1.0,
                ..Camera3::DEFAULT
            };
            let mask = cells.visible(&camera, screen);
            mix(&mut hash, mask);
            mix(&mut hash, cells.cell_of(eye).map_or(255, u64::from));
            mix(&mut hash, cells.neighbors(mask & 0xFF));
            seen[if mask == u64::MAX {
                0
            } else if mask.count_ones() == 1 {
                1
            } else {
                2
            }] += 1;
        }
    }
    // Outside every room, one room, several: each well covered.
    assert!(seen.iter().all(|&n| n > 1000), "{seen:?}");
    assert_eq!(hash, 0x6a90_547e_47f3_7d0b, "{hash:#x} {seen:?}");
}
