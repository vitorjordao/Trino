//! Arrange › Loosen (issue #370, ADR 0126): a small seeded turn, move and
//! scale, so a row of parts does not look ruled. The seed and the limits are
//! kept on the entity (`loosen`), and the resolve turns them into the matrix
//! it draws and collides with: the authored transform stays as it was.
//!
//! Two parts that meet may each move, in opposite directions, so each socket
//! may drift half of what the kit's parts hide.

use trino_core::rng::Rng;
use trino_core::{Mat34, Vec3};

/// What a Loosen may do, each the most in either direction.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Limits {
    /// Degrees about Y.
    pub turn: f32,
    /// Meters, level.
    pub offset: f32,
    /// A share of the size (0.02 is 2%).
    pub scale: f32,
}

impl Limits {
    /// A limit below zero or no number.
    pub fn is_valid(&self) -> bool {
        [self.turn, self.offset, self.scale]
            .iter()
            .all(|v| v.is_finite() && *v >= 0.0)
    }
}

/// The seed an entity gets from a command's seed and its name path: each part
/// its own, the same again for the same command.
pub fn seed_for(seed: u32, path: &str) -> u32 {
    seed ^ trino_core::asset_id(path)
}

/// `-1..=1`.
fn signed(rng: &mut Rng) -> f32 {
    (rng.next_u32() >> 8) as f32 / (1u32 << 23) as f32 - 1.0
}

/// `m` (an entity's world matrix) loosened: turned and scaled about its own
/// origin and moved level. What the resolve draws, collides and hangs the
/// children on.
pub fn loosen(m: &Mat34, seed: u32, limits: &Limits) -> Mat34 {
    if !limits.is_valid() {
        return *m;
    }
    let mut rng = Rng::new(u64::from(seed));
    // (Along the diagonals too, no farther than `offset`.)
    let side = limits.offset * core::f32::consts::FRAC_1_SQRT_2;
    let dx = signed(&mut rng) * side;
    let dz = signed(&mut rng) * side;
    let turn = signed(&mut rng) * limits.turn;
    let scale = 1.0 + signed(&mut rng) * limits.scale;
    let at = Vec3::new(m.m[0][3], m.m[1][3], m.m[2][3]);
    let about = Mat34::from_rotation_scale_translation(
        Vec3::new(0.0, turn.to_radians(), 0.0),
        Vec3::new(scale, scale, scale),
        Vec3::ZERO,
    );
    let mut out = about.mul(&Mat34 {
        m: [
            [m.m[0][0], m.m[0][1], m.m[0][2], 0.0],
            [m.m[1][0], m.m[1][1], m.m[1][2], 0.0],
            [m.m[2][0], m.m[2][1], m.m[2][2], 0.0],
        ],
    });
    out.m[0][3] = at.x + dx;
    out.m[1][3] = at.y;
    out.m[2][3] = at.z + dz;
    out
}

/// The farthest `limits` can move a socket at `arm` from the part's origin.
fn reach(limits: &Limits, arm: Vec3) -> f32 {
    let level = trino_core::math3d::sqrt(arm.x * arm.x + arm.z * arm.z);
    let all = trino_core::math3d::sqrt(arm.dot(arm));
    limits.offset + level * limits.turn.to_radians() + all * limits.scale
}

/// How far `limits` can move any of the sockets, each given from the part's
/// origin in the world's meters.
pub fn drift(limits: &Limits, sockets: &[Vec3]) -> f32 {
    sockets
        .iter()
        .map(|&s| reach(limits, s))
        .fold(limits.offset, f32::max)
}

/// `limits` cut down so that two parts that meet never come apart by more
/// than they hide: every socket drifts `hide / 2` at most.
pub fn held(limits: &Limits, sockets: &[Vec3], hide: f32) -> Limits {
    let most = drift(limits, sockets);
    if sockets.is_empty() || most <= hide * 0.5 {
        return *limits;
    }
    let k = (hide * 0.5 / most).max(0.0);
    // To a thousandth, downward, so the file reads as numbers a person wrote.
    let cut = |v: f32, by: f32| (v * by * 1000.0).floor() / 1000.0;
    Limits {
        turn: cut(limits.turn, k),
        offset: cut(limits.offset, k),
        scale: cut(limits.scale, k),
    }
}

/// What `scene check` says of limits that let a part of a kit come apart.
pub fn problem(limits: &Limits, sockets: &[Vec3], hide: f32) -> Option<String> {
    if !limits.is_valid() {
        return Some("loosen: every limit must be 0 or more".into());
    }
    let most = drift(limits, sockets);
    (!sockets.is_empty() && most > hide * 0.5 + 1e-4).then(|| {
        format!(
            "loosen lets a socket move {most:.3} m; two parts hide {hide} m between them, so \
             each may move {:.3} m",
            hide * 0.5
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const ASKED: Limits = Limits {
        turn: 3.0,
        offset: 0.05,
        scale: 0.03,
    };

    fn sockets() -> Vec<Vec3> {
        [-1.5, 1.5]
            .iter()
            .flat_map(|&x| [Vec3::new(x, 0.0, 0.0), Vec3::new(x, 3.0, 0.0)])
            .collect()
    }

    #[test]
    fn the_same_seed_gives_the_same_matrix() {
        let m = Mat34::from_rotation_scale_translation(
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(1.0, 1.0, 1.0),
            Vec3::new(3.0, 1.0, -2.0),
        );
        assert_eq!(loosen(&m, 5, &ASKED), loosen(&m, 5, &ASKED));
        assert_ne!(loosen(&m, 5, &ASKED), loosen(&m, 6, &ASKED));
        assert_ne!(seed_for(1, "house/wall-1"), seed_for(1, "house/wall-2"));
        // No limits, or limits that are none, change nothing.
        let still = loosen(&m, 5, &Limits::default());
        for (a, b) in still.m.iter().flatten().zip(m.m.iter().flatten()) {
            assert!((a - b).abs() < 1e-6, "{still:?}");
        }
        let bad = Limits {
            turn: -1.0,
            ..ASKED
        };
        assert_eq!(loosen(&m, 5, &bad), m);
    }

    #[test]
    fn two_parts_that_meet_never_come_apart_by_more_than_they_hide() {
        let hide = 0.06;
        let kept = held(&ASKED, &sockets(), hide);
        assert!(kept.turn < ASKED.turn && kept.offset < ASKED.offset);
        assert!(drift(&kept, &sockets()) <= hide / 2.0, "{kept:?}");
        // Two parts end to end, each loosened on its own, over many seeds.
        let (left, right) = (
            Mat34::IDENTITY,
            Mat34::from_rotation_scale_translation(
                Vec3::ZERO,
                Vec3::new(1.0, 1.0, 1.0),
                Vec3::new(3.0, 0.0, 0.0),
            ),
        );
        let mut worst = 0.0f32;
        for seed in 0..2000 {
            let a = loosen(&left, seed_for(seed, "a"), &kept);
            let b = loosen(&right, seed_for(seed, "b"), &kept);
            for y in [0.0, 3.0] {
                let gap = a.transform_point(Vec3::new(1.5, y, 0.0))
                    - b.transform_point(Vec3::new(-1.5, y, 0.0));
                worst = worst.max(trino_core::math3d::sqrt(gap.dot(gap)));
            }
        }
        // Never more than what is hidden, and the room is used.
        assert!(worst <= hide && worst > hide * 0.4, "{worst}");
        // With the limits as asked, they would have come apart.
        let mut asked = 0.0f32;
        for seed in 0..2000 {
            let a = loosen(&left, seed_for(seed, "a"), &ASKED);
            let b = loosen(&right, seed_for(seed, "b"), &ASKED);
            let gap = a.transform_point(Vec3::new(1.5, 3.0, 0.0))
                - b.transform_point(Vec3::new(-1.5, 3.0, 0.0));
            asked = asked.max(trino_core::math3d::sqrt(gap.dot(gap)));
        }
        assert!(asked > hide, "{asked}");
    }

    #[test]
    fn limits_past_what_is_hidden_are_said() {
        assert!(problem(&ASKED, &sockets(), 0.05).unwrap().contains("0.025"));
        assert!(problem(&held(&ASKED, &sockets(), 0.05), &sockets(), 0.05).is_none());
    }
}
